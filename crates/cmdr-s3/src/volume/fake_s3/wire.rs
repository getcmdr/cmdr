//! The fake's wire side: reading one request off a connection, and the answer
//! the scripted [`World`] gives it. The knobs a cell turns live in the parent.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison as _;
use percent_encoding::percent_decode_str;
use tokio::io::AsyncReadExt;

use super::access::Said;
use super::{BUCKET, GetBodies, Stored, Upload, World};

pub(super) const NOT_FOUND: &str = "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";

pub(super) fn ok_xml(body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/xml\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

pub(super) fn error(status: &str, code: &str) -> String {
    let body = format!("<Error><Code>{code}</Code><Message>m</Message></Error>");
    format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// One query parameter's decoded value; a valueless one answers `""`.
fn param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (key == name).then(|| percent_decode_str(value).decode_utf8_lossy().into_owned())
    })
}

/// A request header's value, by case-insensitive name.
pub(super) fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

/// What a write whose `If-Match` doesn't name the object at `key` is answered.
fn refused_by_if_match(world: &World, head: &str, key: &str) -> Option<String> {
    let wanted = header(head, "if-match")?;
    match world.objects.get(key) {
        Some(stored) if stored.etag == wanted => None,
        Some(_) => Some(error("412 Precondition Failed", "PreconditionFailed")),
        None => Some(error("404 Not Found", "NoSuchKey")),
    }
}

fn meta_lines(head: &str) -> Vec<String> {
    head.lines()
        .filter(|l| l.to_ascii_lowercase().starts_with("x-amz-meta-"))
        .map(str::to_string)
        .collect()
}

/// What the fake says to one request; `None` hangs up without an answer.
pub(super) async fn answer(
    world: &Mutex<World>,
    head: &str,
    body: &[u8],
    length: usize,
    answer_after: Duration,
) -> Option<String> {
    let body_len = body.len();
    let mut line = head.lines().next().unwrap_or_default().split(' ');
    let method = line.next().unwrap_or_default().to_string();
    let target = line.next().unwrap_or_default().to_string();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let key = path
        .strip_prefix(&format!("/{BUCKET}/"))
        .map(|key| percent_decode_str(key).decode_utf8_lossy().into_owned());
    if let Some(key) = &key {
        let mut world = world.lock_ignore_poison();
        world.keys_seen.push(key.clone());
        if method == "PUT" && body_len == length && header(head, "x-amz-copy-source").is_none() {
            world.puts += 1;
        }
    }
    if let Some(refusal) = super::access::refused_write(&world.lock_ignore_poison(), head) {
        return Some(refusal);
    }
    let upload_id = param(query, "uploadId");
    let response = match (method.as_str(), key, upload_id) {
        ("PUT", Some(key), Some(id)) if body_len == length => {
            let mut world = world.lock_ignore_poison();
            if world.taken_before_next_part.as_deref() == Some(key.as_str()) {
                world.taken_before_next_part = None;
                world.writes += 1;
                let etag = format!("\"theirs{}\"", world.writes);
                world.objects.insert(
                    key.clone(),
                    Stored {
                        len: 6,
                        etag,
                        meta: Vec::new(),
                        said: Said::default(),
                        second: 0,
                    },
                );
                let ended: Vec<String> = world
                    .uploads
                    .iter()
                    .filter(|(_, upload)| upload.key == key)
                    .map(|(id, _)| id.clone())
                    .collect();
                for ended_id in ended {
                    world.uploads.remove(&ended_id);
                    world.ended_uploads.push(ended_id);
                }
            }
            if world.ended_uploads.contains(&id) {
                return None;
            }
            let number: u32 = param(query, "partNumber").and_then(|n| n.parse().ok()).unwrap_or(0);
            // `UploadPartCopy`: the part is the source range, not a body.
            let copied = header(head, "x-amz-copy-source").map(|_| {
                header(head, "x-amz-copy-source-range")
                    .and_then(|range| range.strip_prefix("bytes="))
                    .and_then(|range| range.split_once('-'))
                    .and_then(|(first, last)| Some(last.parse::<usize>().ok()? - first.parse::<usize>().ok()? + 1))
                    .unwrap_or(0)
            });
            match world.uploads.get_mut(&id) {
                Some(upload) => {
                    upload.parts.insert(number, copied.unwrap_or(body_len));
                    match copied {
                        Some(_) => ok_xml(&format!("<CopyPartResult><ETag>\"p{number}\"</ETag></CopyPartResult>")),
                        None => format!(
                            "HTTP/1.1 200 OK\r\netag: \"p{number}\"\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                        ),
                    }
                }
                None => error("404 Not Found", "NoSuchUpload"),
            }
        }
        ("PUT", Some(_), Some(_)) => return None,
        // `CopyObject`: the source's bytes at the key, with the request's
        // metadata under `REPLACE` and the source's under `COPY`.
        ("PUT", Some(key), None) if header(head, "x-amz-copy-source").is_some() => {
            let source = header(head, "x-amz-copy-source")
                .and_then(|source| source.strip_prefix(&format!("/{BUCKET}/")))
                .map(|key| percent_decode_str(key).decode_utf8_lossy().into_owned())
                .unwrap_or_default();
            let replace = header(head, "x-amz-metadata-directive") == Some("REPLACE");
            let (etag, hang) = {
                let mut world = world.lock_ignore_poison();
                let Some(from) = world.objects.get(&source).cloned() else {
                    return Some(error("404 Not Found", "NoSuchKey"));
                };
                let pin_fails = header(head, "x-amz-copy-source-if-match").is_some_and(|pin| pin != from.etag);
                let taken =
                    header(head, "cf-copy-destination-if-none-match") == Some("*") && world.objects.contains_key(&key);
                if pin_fails || taken {
                    return Some(error("412 Precondition Failed", "PreconditionFailed"));
                }
                world.writes += 1;
                let etag = format!("\"c{}\"", world.writes);
                let meta = if replace { meta_lines(head) } else { from.meta };
                world.objects.insert(
                    key,
                    Stored {
                        len: from.len,
                        etag: etag.clone(),
                        meta,
                        said: Said::by(head),
                        second: 0,
                    },
                );
                (etag, world.hang_up_after_commit)
            };
            if hang {
                return None;
            }
            ok_xml(&format!(
                "<CopyObjectResult><ETag>{etag}</ETag><LastModified>2026-10-02T10:00:00.000Z</LastModified></CopyObjectResult>"
            ))
        }
        ("PUT", Some(key), None) if body_len < length => {
            let mut world = world.lock_ignore_poison();
            if world.keep_cut_off_bodies {
                world.writes += 1;
                let etag = format!("\"v{}\"", world.writes);
                world.objects.insert(
                    key,
                    Stored {
                        len: body_len,
                        etag,
                        meta: meta_lines(head),
                        said: Said::by(head),
                        second: 0,
                    },
                );
            }
            // Cut off: a well-behaved S3 publishes nothing.
            return None;
        }
        ("PUT", Some(key), None) => {
            let (etag, hang) = {
                let mut world = world.lock_ignore_poison();
                if header(head, "if-none-match") == Some("*") && world.objects.contains_key(&key) {
                    return Some(error("412 Precondition Failed", "PreconditionFailed"));
                }
                if let Some(refusal) = refused_by_if_match(&world, head, &key) {
                    return Some(refusal);
                }
                let fault = world.fault_puts > 0;
                if fault {
                    world.fault_puts -= 1;
                    if !world.fault_puts_after_commit || world.fault_puts > 0 {
                        return Some(error("500 Internal Server Error", "InternalError"));
                    }
                    world.fault_puts_after_commit = false;
                }
                world.writes += 1;
                let etag = format!("\"v{}\"", world.writes);
                world.objects.insert(
                    key,
                    Stored {
                        len: body_len,
                        etag: etag.clone(),
                        meta: meta_lines(head),
                        said: Said::by(head),
                        second: 0,
                    },
                );
                if fault {
                    return Some(error("500 Internal Server Error", "InternalError"));
                }
                (etag, world.hang_up_after_commit)
            };
            if hang {
                return None;
            }
            tokio::time::sleep(answer_after).await;
            format!("HTTP/1.1 200 OK\r\netag: {etag}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
        }
        ("POST", Some(key), None) if param(query, "uploads").is_some() => {
            let mut world = world.lock_ignore_poison();
            world.writes += 1;
            let id = format!("up{}", world.writes);
            world.uploads.insert(
                id.clone(),
                Upload {
                    key: key.clone(),
                    meta: meta_lines(head),
                    said: Said::by(head),
                    parts: BTreeMap::new(),
                },
            );
            ok_xml(&format!(
                "<InitiateMultipartUploadResult><Bucket>{BUCKET}</Bucket><Key>{key}</Key><UploadId>{id}</UploadId></InitiateMultipartUploadResult>"
            ))
        }
        ("POST", Some(key), Some(id)) => {
            let mut world = world.lock_ignore_poison();
            if world.hang_up_before_completing {
                return None;
            }
            if let Some(refusal) = refused_by_if_match(&world, head, &key) {
                return Some(refusal);
            }
            let Some(upload) = world.uploads.remove(&id) else {
                return Some(error("404 Not Found", "NoSuchUpload"));
            };
            let etag = format!("\"m{}-{}\"", world.writes, upload.parts.len());
            world.objects.insert(
                key.clone(),
                Stored {
                    len: upload.parts.values().sum(),
                    etag: etag.clone(),
                    meta: upload.meta,
                    said: upload.said,
                    second: 0,
                },
            );
            if world.hang_up_after_commit {
                return None;
            }
            ok_xml(&format!(
                "<CompleteMultipartUploadResult><Bucket>{BUCKET}</Bucket><Key>{key}</Key><ETag>{etag}</ETag></CompleteMultipartUploadResult>"
            ))
        }
        ("DELETE", Some(_), Some(id)) => match world.lock_ignore_poison().uploads.remove(&id) {
            Some(_) => "HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n".into(),
            None => error("404 Not Found", "NoSuchUpload"),
        },
        // `ListParts`, answered with no parts: only whether the upload exists.
        ("GET", Some(key), Some(id)) => match world.lock_ignore_poison().uploads.get(&id) {
            Some(_) => ok_xml(&format!(
                "<ListPartsResult><Bucket>{BUCKET}</Bucket><Key>{key}</Key><UploadId>{id}</UploadId><IsTruncated>false</IsTruncated></ListPartsResult>"
            )),
            None => error("404 Not Found", "NoSuchUpload"),
        },
        ("HEAD", Some(key), None) if head_is_faulted(world) || head_of_it_is_faulted(world, &key) => {
            "HTTP/1.1 500 Internal Server Error\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into()
        }
        ("HEAD", Some(key), None) => match head_then_maybe_replace(world, &key) {
            Some(stored) => format!(
                "HTTP/1.1 200 OK\r\n{}etag: {}\r\nlast-modified: Fri, 02 Oct 2026 10:00:{:02} GMT\r\n{}{}connection: close\r\n\r\n",
                if world.lock_ignore_poison().heads_without_length {
                    String::new()
                } else {
                    format!("content-length: {}\r\n", stored.len)
                },
                stored.etag,
                stored.second,
                stored.said.tag_count(&world.lock_ignore_poison().access),
                stored.meta.iter().map(|m| format!("{m}\r\n")).collect::<String>()
            ),
            None => NOT_FOUND.into(),
        },
        ("GET", Some(key), None) if param(query, "acl").is_some() => {
            super::access::acl_answer(&mut world.lock_ignore_poison(), &key)
        }
        ("GET", Some(key), None) if param(query, "tagging").is_some() => {
            super::access::tags_answer(&mut world.lock_ignore_poison(), &key)
        }
        ("GET", Some(key), None) => {
            let world = world.lock_ignore_poison();
            match (world.gets, world.objects.get(&key)) {
                (Some(gets), Some(stored)) => object_body(gets, stored.len, header(head, "range")),
                (Some(_), None) => NOT_FOUND.into(),
                (None, _) => "HTTP/1.1 501 Not Implemented\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into(),
            }
        }
        ("DELETE", Some(key), None) => {
            let mut world = world.lock_ignore_poison();
            world.deletes += 1;
            if world.refuses_deletes {
                return Some(error("403 Forbidden", "AccessDenied"));
            }
            world.objects.remove(&key);
            "HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n".into()
        }
        ("GET", None, None) if param(query, "uploads").is_some() => {
            let open = world.lock_ignore_poison().upload_listings_open.clone();
            if let Some(mut open) = open
                && !*open.borrow()
            {
                world.lock_ignore_poison().held_upload_listings += 1;
                let _ = open.wait_for(|open| *open).await;
                world.lock_ignore_poison().held_upload_listings -= 1;
            }
            let world = world.lock_ignore_poison();
            let uploads: String = world
                .uploads
                .iter()
                .map(|(id, upload)| format!("<Upload><Key>{}</Key><UploadId>{id}</UploadId></Upload>", upload.key))
                .collect();
            ok_xml(&format!(
                "<ListMultipartUploadsResult><Bucket>{BUCKET}</Bucket><IsTruncated>false</IsTruncated>{uploads}</ListMultipartUploadsResult>"
            ))
        }
        ("GET", None, None) if query.contains("list-type=2") => list(world, query),
        ("GET", None, None) if param(query, "versioning").is_some() => {
            let mut world = world.lock_ignore_poison();
            world.versioning_asks += 1;
            match &world.versioning {
                Some(body) => ok_xml(body),
                None => "HTTP/1.1 501 Not Implemented\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into(),
            }
        }
        ("POST", None, None) if param(query, "delete").is_some() => batch_delete(world, body),
        _ => "HTTP/1.1 501 Not Implemented\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into(),
    };
    Some(response)
}

/// An object GET of `len` bytes as [`GetBodies`] shapes it, from the start of
/// a `Range: bytes=<start>-` header when there is one.
fn object_body(gets: GetBodies, len: usize, range: Option<&str>) -> String {
    let start = range
        .and_then(|range| range.strip_prefix("bytes="))
        .and_then(|range| range.strip_suffix('-'))
        .and_then(|start| start.parse::<usize>().ok());
    let (status, content_range, from) = match start {
        Some(start) => (
            "206 Partial Content",
            format!("content-range: bytes {start}-{}/{len}\r\n", len.saturating_sub(1)),
            start,
        ),
        None => ("200 OK", String::new(), 0),
    };
    let sent = len.saturating_sub(from).min(gets.cut_after.unwrap_or(usize::MAX));
    let length = match gets.names_length {
        true => format!("content-length: {}\r\n", len.saturating_sub(from)),
        false => String::new(),
    };
    format!(
        "HTTP/1.1 {status}\r\n{content_range}{length}connection: close\r\n\r\n{}",
        "x".repeat(sent)
    )
}

/// Takes one off the HEADs that fault after a write.
fn head_is_faulted(world: &Mutex<World>) -> bool {
    let mut world = world.lock_ignore_poison();
    let writes = world.writes;
    match &mut world.fault_heads {
        Some((before, left)) if writes > *before && *left > 0 => {
            *left -= 1;
            true
        }
        _ => false,
    }
}

/// Whether a HEAD of `key` faults, taking one off those that still answer.
fn head_of_it_is_faulted(world: &Mutex<World>, key: &str) -> bool {
    match &mut world.lock_ignore_poison().fault_heads_of {
        Some((of, left)) if of == key => {
            let faults = *left == 0;
            *left = left.saturating_sub(1);
            faults
        }
        _ => false,
    }
}

/// The object at `key` as a HEAD sees it, replacing it afterwards when a cell
/// asked for that ([`super::FakeS3::replace_after_head`]).
fn head_then_maybe_replace(world: &Mutex<World>, key: &str) -> Option<Stored> {
    let mut world = world.lock_ignore_poison();
    let seen = world.objects.get(key).cloned()?;
    let mut due = Vec::new();
    world.replace_after_head.retain_mut(|replacement| {
        if replacement.looked_at == key {
            replacement.heads_left -= 1;
        }
        if replacement.heads_left == 0 {
            due.push((replacement.replaced.clone(), replacement.same_bytes));
        }
        replacement.heads_left > 0
    });
    for (replaced, same_bytes) in due {
        world.replace_later(&replaced, same_bytes);
    }
    let gone = match &mut world.delete_after_head {
        Some((of, left, gone)) if of == key => {
            *left -= 1;
            (*left == 0).then(|| gone.clone())
        }
        _ => None,
    };
    if let Some(gone) = gone {
        world.delete_after_head = None;
        world.objects.remove(&gone);
    }
    Some(seen)
}

/// How many keys one listing page holds, as S3's.
const PAGE: usize = 1_000;

/// `ListObjectsV2`, every match as `Contents` (no delimiter folding), a thousand a page
/// (the token is the last key of the page before), and ❗ B2's refusal of a prefix no key could carry.
fn list(world: &Mutex<World>, query: &str) -> String {
    let prefix = param(query, "prefix").unwrap_or_default();
    let mut world = world.lock_ignore_poison();
    world.listed.push(prefix.clone());
    if prefix.len() > 1024 {
        return error("400 Bad Request", "InvalidRequest");
    }
    let after = param(query, "continuation-token").or_else(|| param(query, "start-after"));
    let matching: Vec<(&String, &Stored)> = world
        .objects
        .iter()
        .filter(|(key, _)| key.starts_with(&prefix) && after.as_ref().is_none_or(|after| *key > after))
        .take(PAGE + 1)
        .collect();
    let truncated = matching.len() > PAGE;
    let page = &matching[..matching.len().min(PAGE)];
    let next = page.last().filter(|_| truncated).map_or(String::new(), |(key, _)| {
        format!("<NextContinuationToken>{key}</NextContinuationToken>")
    });
    let contents: String = page
        .iter()
        .map(|(key, stored)| {
            format!(
                "<Contents><Key>{key}</Key><Size>{}</Size><ETag>{}</ETag><LastModified>2026-10-02T10:00:{:02}.000Z</LastModified></Contents>",
                stored.len, stored.etag, stored.second
            )
        })
        .collect();
    ok_xml(&format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult><Name>{BUCKET}</Name><Prefix>{prefix}</Prefix><IsTruncated>{truncated}</IsTruncated>{next}{contents}</ListBucketResult>"
    ))
}

/// `DeleteObjects`: every `<Key>` in the body removed, a quiet (empty)
/// `DeleteResult`, unless a throttle was scripted.
fn batch_delete(world: &Mutex<World>, body: &[u8]) -> String {
    let mut world = world.lock_ignore_poison();
    if world.throttle_batch_deletes > 0 {
        world.throttle_batch_deletes -= 1;
        return error("503 Service Unavailable", "SlowDown");
    }
    world.batch_deletes += 1;
    let text = String::from_utf8_lossy(body);
    for piece in text.split("<Key>").skip(1) {
        if let Some((key, _)) = piece.split_once("</Key>") {
            world.objects.remove(key);
        }
    }
    ok_xml("<DeleteResult></DeleteResult>")
}

/// The request head, the body bytes that arrived, and the `Content-Length`.
pub(super) async fn read_request(
    socket: &mut tokio::net::TcpStream,
    world: &Mutex<World>,
) -> Option<(String, Vec<u8>, usize)> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 65536];
    let head_end = loop {
        let read = socket.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let length: usize = head
        .lines()
        .skip(1)
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())?
        })
        .unwrap_or(0);
    // The body is kept for the small requests that carry one to read
    // (`DeleteObjects`); an upload's bytes are only counted.
    let mut body = buffer[head_end..].to_vec();
    let mut body_len = body.len();
    world.lock_ignore_poison().body_bytes += body_len;
    while body_len < length {
        let rate = world.lock_ignore_poison().read_rate;
        // A small read under a rate, so the pace holds piece by piece.
        let want = if rate.is_some() { 16 * 1024 } else { chunk.len() };
        match socket.read(&mut chunk[..want]).await {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                world.lock_ignore_poison().body_bytes += read;
                if let Some(rate) = rate {
                    // allowed-test-sleep: the pace IS this fake's slow uplink.
                    tokio::time::sleep(Duration::from_secs_f64(read as f64 / rate as f64)).await;
                }
                body_len += read;
                if body.len() < 1 << 20 {
                    body.extend_from_slice(&chunk[..read]);
                }
            }
        }
    }
    body.resize(body_len, 0);
    Some((head, body, length))
}
