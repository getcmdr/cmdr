//! One client's connection to the in-memory server: its frames, and an answer to each request.

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use cmdr_fs::ignore_poison::IgnorePoison;
use smb2::msg::change_notify::ChangeNotifyRequest;
use smb2::msg::close::{CloseRequest, CloseResponse};
use smb2::msg::create::{CreateAction, CreateDisposition, CreateRequest, CreateResponse};
use smb2::msg::directory_info::{DirectoryInfoEntry, pack_entries};
use smb2::msg::flush::FlushRequest;
use smb2::msg::header::{ErrorResponse, Header};
use smb2::msg::ioctl::IoctlRequest;
use smb2::msg::negotiate::NegotiateResponse;
use smb2::msg::query_directory::{QueryDirectoryRequest, QueryDirectoryResponse};
use smb2::msg::query_info::{InfoType, QueryInfoRequest, QueryInfoResponse};
use smb2::msg::read::{ReadRequest, ReadResponse};
use smb2::msg::session_setup::{SessionFlags, SessionSetupResponse};
use smb2::msg::set_info::{SetInfoRequest, SetInfoResponse};
use smb2::msg::tree_connect::{ShareType, TreeConnectRequest, TreeConnectResponse};
use smb2::msg::write::{WriteRequest, WriteResponse};
use smb2::pack::{FileTime, Guid, Pack, ReadCursor, Unpack, WriteCursor};
use smb2::types::flags::{Capabilities, FileAccessMask, SecurityMode, ShareCapabilities, ShareFlags};
use smb2::types::status::NtStatus;
use smb2::types::{Command, Dialect, FileId, OplockLevel, SessionId, TreeId};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;

mod server_copy;

use super::{EPOCH_2024, HeldRequest, HoldAt, Node, Rule, Shared, name_of, parent_of};

const OPTION_DIRECTORY: u32 = 0x0000_0001;
const OPTION_NON_DIRECTORY: u32 = 0x0000_0040;
/// What one client may have outstanding. Big enough that no test waits on credits.
const CREDIT_WINDOW: u16 = 512;
const MAX_IO: u32 = 1024 * 1024;
/// A related request in a compound names its file with this.
const PREVIOUS_FILE: u64 = u64::MAX;

/// One open handle.
struct Handle {
    share: String,
    path: String,
    delete_on_close: bool,
    /// Whether the listing already went out: one batch carries a whole folder.
    listed: bool,
}

/// One client's connection.
struct Client<'a> {
    shared: &'a Shared,
    trees: HashMap<u32, String>,
    handles: HashMap<u64, Handle>,
    next: u64,
    /// The long polls waiting for a change, which only a CANCEL ends.
    polls: Vec<Header>,
    /// Fires when the client hangs up, so a held request doesn't outlive it.
    hung_up: tokio_util::sync::CancellationToken,
    /// Whether an earlier request of the frame being answered changed the share.
    frame_changed_something: bool,
}

/// What a request came to: an answer, a refusal, or nothing to send.
enum Reply {
    Body(NtStatus, Box<dyn Pack + Send>),
    Nothing,
}

impl Reply {
    fn ok(body: impl Pack + 'static) -> Self {
        Self::Body(NtStatus::SUCCESS, Box::new(body))
    }

    fn refused(status: NtStatus) -> Self {
        Self::Body(
            status,
            Box::new(ErrorResponse {
                error_context_count: 0,
                error_data: Vec::new(),
            }),
        )
    }
}

/// The body of an answer that says nothing but "done" (a structure size of 4).
struct Done;

impl Pack for Done {
    fn pack(&self, cursor: &mut WriteCursor) {
        cursor.write_u16_le(4);
        cursor.write_u16_le(0);
    }
}

pub(super) async fn serve(shared: &Shared, stream: TcpStream) {
    let _ = stream.set_nodelay(true);
    let (read, mut write) = stream.into_split();
    let hung_up = tokio_util::sync::CancellationToken::new();
    let (frames_tx, mut frames) = mpsc::unbounded_channel();
    // Reads on while a request is held, so the client hanging up is noticed.
    let reader = tokio::spawn(read_frames(read, frames_tx, hung_up.clone()));
    let mut client = Client {
        shared,
        trees: HashMap::new(),
        handles: HashMap::new(),
        next: 1,
        polls: Vec::new(),
        hung_up: hung_up.clone(),
        frame_changed_something: false,
    };
    loop {
        let frame = tokio::select! {
            biased;
            () = hung_up.cancelled() => break,
            frame = frames.recv() => frame,
        };
        let Some(frame) = frame else { break };
        let Some(answer) = client.answer(&frame).await else {
            break;
        };
        if !answer.is_empty() && send(&mut write, &answer).await.is_err() {
            break;
        }
    }
    reader.abort();
}

async fn read_frames(
    mut from: OwnedReadHalf,
    frames: mpsc::UnboundedSender<Vec<u8>>,
    hung_up: tokio_util::sync::CancellationToken,
) {
    let _hung_up = hung_up.drop_guard();
    loop {
        let mut prefix = [0u8; 4];
        if from.read_exact(&mut prefix).await.is_err() {
            return;
        }
        let mut frame = vec![0u8; u32::from_be_bytes([0, prefix[1], prefix[2], prefix[3]]) as usize];
        // ❗ A frame cut short never reaches the server, as a real one discards it.
        if from.read_exact(&mut frame).await.is_err() || frames.send(frame).is_err() {
            return;
        }
    }
}

async fn send(to: &mut OwnedWriteHalf, message: &[u8]) -> std::io::Result<()> {
    let len = u32::try_from(message.len()).expect("an answer fits a frame");
    to.write_all(&len.to_be_bytes()).await?;
    to.write_all(message).await
}

impl Client<'_> {
    /// Answers every request in `frame` in one frame, or `None` once the client hung
    /// up while a request was held.
    async fn answer(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        let mut out: Vec<u8> = Vec::new();
        let mut rest = frame;
        let mut previous_file = PREVIOUS_FILE;
        let mut previous_tree = None;
        let mut failed = None;
        let mut last_start = None;
        self.frame_changed_something = false;
        loop {
            let mut cursor = ReadCursor::new(rest);
            let mut header = Header::unpack(&mut cursor).expect("a plain SMB2 request");
            let next = header.next_command as usize;
            let body = &rest[Header::SIZE..if next == 0 { rest.len() } else { next }];
            header.tree_id = header.tree_id.filter(|id| id.0 != u32::MAX).or(previous_tree);
            previous_tree = header.tree_id;

            // A related request after a refused one is refused the same way.
            let reply = match failed {
                Some(status) => Reply::refused(status),
                None => self.handle(&header, body, &mut previous_file).await?,
            };
            if let Reply::Body(status, reply) = reply {
                if status.is_error() && next != 0 {
                    failed = Some(status);
                }
                if let Some(start) = last_start {
                    out.resize(out.len().next_multiple_of(8), 0);
                    let offset = u32::try_from(out.len() - start).expect("a frame fits");
                    out[start + 20..start + 24].copy_from_slice(&offset.to_le_bytes());
                }
                last_start = Some(out.len());
                out.extend_from_slice(&packed(&header, status, reply.as_ref()));
            }
            if next == 0 {
                return Some(out);
            }
            rest = &rest[next..];
        }
    }

    /// Stops at `request` on `path` when a test asked for it. `None` once the client
    /// hung up meanwhile.
    async fn held(&self, request: HeldRequest, path: &str, at: HoldAt) -> Option<()> {
        let Some(point) = self.shared.stop_at(request, path, at) else {
            return Some(());
        };
        point.reached.add_permits(1);
        tokio::select! {
            biased;
            () = point.released.cancelled() => Some(()),
            () = self.hung_up.cancelled() => self.frame_changed_something.then_some(()),
        }
    }

    async fn handle(&mut self, header: &Header, body: &[u8], previous_file: &mut u64) -> Option<Reply> {
        let mut cursor = ReadCursor::new(body);
        let mut file = |id: FileId| {
            if id.volatile != PREVIOUS_FILE {
                *previous_file = id.volatile;
            }
            *previous_file
        };
        Some(match header.command {
            Command::Negotiate => Reply::ok(negotiated(self.shared)),
            Command::SessionSetup => signed_in(body),
            Command::TreeConnect => {
                let request = TreeConnectRequest::unpack(&mut cursor).expect("a TREE_CONNECT");
                self.connect_tree(header, name_of(&request.path.replace('\\', "/")))
            }
            Command::TreeDisconnect | Command::Logoff | Command::Echo => Reply::ok(Done),
            Command::Create => {
                let request = CreateRequest::unpack(&mut cursor).expect("a CREATE");
                let path = request.name.replace('\\', "/");
                self.held(HeldRequest::Open, &path, HoldAt::BeforeItHappens).await?;
                let reply = self.open(header, &request, &path, previous_file);
                self.held(HeldRequest::Open, &path, HoldAt::BeforeTheAnswer).await?;
                reply
            }
            Command::Close => {
                let request = CloseRequest::unpack(&mut cursor).expect("a CLOSE");
                let id = file(request.file_id);
                let deletes = self.handles.get(&id).is_some_and(|handle| handle.delete_on_close);
                let kind = if deletes {
                    HeldRequest::Delete
                } else {
                    HeldRequest::Close
                };
                let path = self.path_of(id);
                self.held(kind, &path, HoldAt::BeforeItHappens).await?;
                let reply = self.close(id);
                self.held(kind, &path, HoldAt::BeforeTheAnswer).await?;
                reply
            }
            Command::Flush => {
                let request = FlushRequest::unpack(&mut cursor).expect("a FLUSH");
                self.flush(file(request.file_id))
            }
            Command::Ioctl => {
                let request = IoctlRequest::unpack(&mut cursor).expect("an IOCTL");
                self.control(file(request.file_id), &request)
            }
            Command::Read => {
                let request = ReadRequest::unpack(&mut cursor).expect("a READ");
                let id = file(request.file_id);
                let path = self.path_of(id);
                self.held(HeldRequest::Read, &path, HoldAt::BeforeItHappens).await?;
                self.read(id, request.offset, request.length)
            }
            Command::Write => {
                let request = WriteRequest::unpack(&mut cursor).expect("a WRITE");
                let id = file(request.file_id);
                let path = self.path_of(id);
                self.held(HeldRequest::Write, &path, HoldAt::BeforeItHappens).await?;
                let reply = self.write(id, request.offset, &request.data);
                self.held(HeldRequest::Write, &path, HoldAt::BeforeTheAnswer).await?;
                reply
            }
            Command::QueryDirectory => {
                let request = QueryDirectoryRequest::unpack(&mut cursor).expect("a QUERY_DIRECTORY");
                let id = file(request.file_id);
                self.list(id, &request)
            }
            Command::QueryInfo => {
                let request = QueryInfoRequest::unpack(&mut cursor).expect("a QUERY_INFO");
                let id = file(request.file_id);
                self.query(id, &request)
            }
            Command::SetInfo => {
                let request = SetInfoRequest::unpack(&mut cursor).expect("a SET_INFO");
                let id = file(request.file_id);
                let path = self.path_of(id);
                let renames = request.info_type == InfoType::File && request.file_info_class == 10;
                if renames {
                    self.held(HeldRequest::Rename, &path, HoldAt::BeforeItHappens).await?;
                }
                let reply = self.set(id, &request);
                if renames {
                    self.held(HeldRequest::Rename, &path, HoldAt::BeforeTheAnswer).await?;
                }
                reply
            }
            Command::ChangeNotify => {
                ChangeNotifyRequest::unpack(&mut cursor).expect("a CHANGE_NOTIFY");
                self.polls.push(header.clone());
                Reply::Nothing
            }
            Command::Cancel => {
                self.polls.retain(|poll| poll.message_id != header.message_id);
                Reply::Nothing
            }
            _ => Reply::refused(NtStatus::NOT_SUPPORTED),
        })
    }

    fn path_of(&self, id: u64) -> String {
        self.handles
            .get(&id)
            .map(|handle| handle.path.clone())
            .unwrap_or_default()
    }

    fn connect_tree(&mut self, header: &Header, share: &str) -> Reply {
        if !self.shared.shares.lock_ignore_poison().contains_key(share) {
            return Reply::refused(NtStatus::BAD_NETWORK_NAME);
        }
        // The id a client gets is its message's, which never repeats on a connection.
        let id = u32::try_from(header.message_id.0).expect("a test sends few messages") + 1;
        self.trees.insert(id, share.to_string());
        Reply::ok(TreeConnectResponse {
            share_type: ShareType::Disk,
            share_flags: ShareFlags::default(),
            capabilities: ShareCapabilities::default(),
            maximal_access: 0x001F_01FF,
        })
    }

    fn open(&mut self, header: &Header, request: &CreateRequest, path: &str, previous_file: &mut u64) -> Reply {
        let Some(share) = header.tree_id.and_then(|id| self.trees.get(&id.0)).cloned() else {
            return Reply::refused(NtStatus::NETWORK_NAME_DELETED);
        };
        let mut shares = self.shared.shares.lock_ignore_poison();
        let tree = shares.get_mut(&share).expect("connected to a share it offers");
        let wants_folder = request.create_options & OPTION_DIRECTORY != 0;
        let refuses_folder = request.create_options & OPTION_NON_DIRECTORY != 0;
        let creates = !matches!(
            request.create_disposition,
            CreateDisposition::FileOpen | CreateDisposition::FileOverwrite
        );
        let empties = matches!(
            request.create_disposition,
            CreateDisposition::FileSupersede | CreateDisposition::FileOverwrite | CreateDisposition::FileOverwriteIf
        );
        let may_delete = request.desired_access.0 & FileAccessMask::DELETE != 0;
        if may_delete && self.shared.goes_by(Rule::NoDeleteRights) || creates && self.shared.goes_by(Rule::ReadOnly) {
            self.shared.refused_opens.fetch_add(1, Ordering::SeqCst);
            return Reply::refused(NtStatus::ACCESS_DENIED);
        }
        if may_delete && !creates && self.shared.goes_by(Rule::KeepsLostFilesOpen) {
            self.shared.refused_opens.fetch_add(1, Ordering::SeqCst);
            return Reply::refused(NtStatus::SHARING_VIOLATION);
        }
        let has_parent = tree.contains_key(parent_of(path));
        let action = match tree.get_mut(path) {
            Some(_) if request.create_disposition == CreateDisposition::FileCreate => {
                return Reply::refused(NtStatus::OBJECT_NAME_COLLISION);
            }
            Some(node) if node.data.is_none() && refuses_folder => {
                return Reply::refused(NtStatus::FILE_IS_A_DIRECTORY);
            }
            Some(node) if node.data.is_some() && wants_folder => {
                return Reply::refused(NtStatus::NOT_A_DIRECTORY);
            }
            Some(node) if empties => {
                node.data = Some(Vec::new());
                CreateAction::FileOverwritten
            }
            Some(_) => CreateAction::FileOpened,
            None if !has_parent => return Reply::refused(NtStatus::OBJECT_PATH_NOT_FOUND),
            None if !creates => return Reply::refused(NtStatus::OBJECT_NAME_NOT_FOUND),
            None => {
                let node = self.shared.node((!wants_folder).then(Vec::new));
                tree.insert(path.to_string(), node);
                CreateAction::FileCreated
            }
        };
        self.frame_changed_something |= action != CreateAction::FileOpened;
        let node = &tree[path];
        let id = self.next;
        self.next += 1;
        *previous_file = id;
        self.handles.insert(
            id,
            Handle {
                share,
                path: path.to_string(),
                delete_on_close: false,
                listed: false,
            },
        );
        Reply::ok(CreateResponse {
            oplock_level: OplockLevel::None,
            flags: 0,
            create_action: action,
            creation_time: node.created,
            last_access_time: node.modified,
            last_write_time: node.modified,
            change_time: node.modified,
            allocation_size: node.size(),
            end_of_file: node.size(),
            file_attributes: node.attributes(),
            file_id: FileId {
                persistent: id,
                volatile: id,
            },
            create_contexts: Vec::new(),
        })
    }

    /// Runs `act` on the entry behind handle `id`.
    fn on_node(&mut self, id: u64, act: impl FnOnce(&mut Node) -> Reply) -> Reply {
        let Some(handle) = self.handles.get(&id) else {
            return Reply::refused(NtStatus::FILE_CLOSED);
        };
        let mut shares = self.shared.shares.lock_ignore_poison();
        match shares
            .get_mut(&handle.share)
            .and_then(|tree| tree.get_mut(&handle.path))
        {
            Some(node) => act(node),
            None => Reply::refused(NtStatus::FILE_CLOSED),
        }
    }

    fn close(&mut self, id: u64) -> Reply {
        if self.shared.goes_by(Rule::RefusesToCloseADelete) && self.handles.get(&id).is_some_and(|h| h.delete_on_close)
        {
            return Reply::refused(NtStatus::ACCESS_DENIED);
        }
        let Some(handle) = self.handles.remove(&id) else {
            return Reply::refused(NtStatus::FILE_CLOSED);
        };
        let mut shares = self.shared.shares.lock_ignore_poison();
        let tree = shares.get_mut(&handle.share).expect("opened on a share it offers");
        let (modified, size, attributes) = tree.get(&handle.path).map_or((EPOCH_2024, 0, 0), |node| {
            (node.modified, node.size(), node.attributes())
        });
        if handle.delete_on_close {
            tree.remove(&handle.path);
        }
        Reply::ok(CloseResponse {
            flags: 1,
            creation_time: modified,
            last_access_time: modified,
            last_write_time: modified,
            change_time: modified,
            allocation_size: size,
            end_of_file: size,
            file_attributes: attributes,
        })
    }

    fn read(&mut self, id: u64, offset: u64, length: u32) -> Reply {
        self.on_node(id, |node| {
            let Some(data) = &node.data else {
                return Reply::refused(NtStatus::FILE_IS_A_DIRECTORY);
            };
            let start = usize::try_from(offset)
                .expect("a test file fits memory")
                .min(data.len());
            let end = (start + length as usize).min(data.len());
            if start == end {
                return Reply::refused(NtStatus::END_OF_FILE);
            }
            Reply::ok(ReadResponse {
                data_offset: 80,
                data_remaining: 0,
                flags: 0,
                data: data[start..end].to_vec(),
            })
        })
    }

    fn write(&mut self, id: u64, offset: u64, bytes: &[u8]) -> Reply {
        let bytes = match self.shared.goes_by(Rule::CutsWritesShort) {
            true => &bytes[..bytes.len() / 2],
            false => bytes,
        };
        self.on_node(id, |node| {
            let Some(data) = &mut node.data else {
                return Reply::refused(NtStatus::FILE_IS_A_DIRECTORY);
            };
            let start = usize::try_from(offset).expect("a test file fits memory");
            let end = start + bytes.len();
            if data.len() < end {
                data.resize(end, 0);
            }
            data[start..end].copy_from_slice(bytes);
            node.on_disk = false;
            Reply::ok(WriteResponse {
                count: u32::try_from(bytes.len()).expect("one WRITE fits a frame"),
                remaining: 0,
                write_channel_info_offset: 0,
                write_channel_info_length: 0,
            })
        })
    }

    fn flush(&mut self, id: u64) -> Reply {
        if self.shared.refuses_flushes.load(Ordering::SeqCst) {
            return Reply::refused(NtStatus::DISK_FULL);
        }
        self.on_node(id, |node| {
            node.on_disk = true;
            Reply::ok(Done)
        })
    }

    fn list(&mut self, id: u64, request: &QueryDirectoryRequest) -> Reply {
        let Some(handle) = self.handles.get_mut(&id) else {
            return Reply::refused(NtStatus::FILE_CLOSED);
        };
        if std::mem::replace(&mut handle.listed, true) {
            return Reply::refused(NtStatus::NO_MORE_FILES);
        }
        if handle.path.is_empty() {
            self.shared.top_listings.fetch_add(1, Ordering::SeqCst);
        }
        let shares = self.shared.shares.lock_ignore_poison();
        let row = |name: &str, node: &Node| DirectoryInfoEntry {
            creation_time: node.created,
            last_access_time: node.modified,
            last_write_time: node.modified,
            change_time: node.modified,
            end_of_file: node.size(),
            allocation_size: node.size(),
            file_attributes: node.attributes(),
            file_id: Some(node.id),
            file_name: name.to_string(),
            ..DirectoryInfoEntry::default()
        };
        let tree = &shares[&handle.share];
        let rows: Vec<_> = tree
            .get(&handle.path)
            .filter(|_| !(handle.path.is_empty() && self.shared.whole_drives.load(Ordering::SeqCst)))
            .map(|node| row(".", node))
            .into_iter()
            .chain(
                tree.iter()
                    .filter(|(path, _)| !path.is_empty() && parent_of(path) == handle.path)
                    .map(|(path, node)| row(name_of(path), node)),
            )
            .collect();
        if rows.is_empty() {
            return Reply::refused(NtStatus::NO_MORE_FILES);
        }
        match pack_entries(request.file_information_class, &rows) {
            Ok(output_buffer) => Reply::ok(QueryDirectoryResponse { output_buffer }),
            Err(_) => Reply::refused(NtStatus::INVALID_INFO_CLASS),
        }
    }

    fn query(&mut self, id: u64, request: &QueryInfoRequest) -> Reply {
        let (kind, class) = (request.info_type, request.file_info_class);
        let numbers_files = !self.shared.goes_by(Rule::NumbersNoFiles);
        self.on_node(id, |node| {
            let mut out = WriteCursor::new();
            match (kind, class) {
                (InfoType::File, 4) => basic_info(node, &mut out),
                (InfoType::File, 5) => standard_info(node, &mut out),
                (InfoType::File, 6) => out.write_u64_le(if numbers_files { node.id } else { 0 }),
                (InfoType::File, 35) => {
                    out.write_u32_le(node.attributes());
                    out.write_u32_le(0);
                }
                // The volume's creation date, serial, and an empty label.
                (InfoType::Filesystem, 1) => {
                    EPOCH_2024.pack(&mut out);
                    out.write_u32_le(0x00C0_FFEE);
                    out.write_u32_le(0);
                    out.write_u16_le(0);
                }
                // No named streams, so the backend asks for none.
                (InfoType::Filesystem, 5) => {
                    out.write_u32_le(0);
                    out.write_u32_le(255);
                    out.write_u32_le(0);
                }
                // A terabyte in all, half of it free.
                (InfoType::Filesystem, 7) => {
                    out.write_u64_le(1 << 28);
                    out.write_u64_le(1 << 27);
                    out.write_u64_le(1 << 27);
                    out.write_u32_le(8);
                    out.write_u32_le(512);
                }
                _ => return Reply::refused(NtStatus::INVALID_INFO_CLASS),
            }
            Reply::ok(QueryInfoResponse {
                output_buffer: out.into_inner(),
            })
        })
    }

    fn set(&mut self, id: u64, request: &SetInfoRequest) -> Reply {
        let mut buffer = ReadCursor::new(&request.buffer);
        match (request.info_type, request.file_info_class) {
            (InfoType::File, 4) => {
                let created = buffer.read_u64_le().unwrap_or(0);
                let _accessed = buffer.read_u64_le();
                let modified = buffer.read_u64_le().unwrap_or(0);
                // 0 and -1 both mean "leave it".
                let stamped = |time: u64| (time != 0 && time != u64::MAX).then_some(FileTime(time));
                self.on_node(id, |node| {
                    node.created = stamped(created).unwrap_or(node.created);
                    node.modified = stamped(modified).unwrap_or(node.modified);
                    Reply::ok(SetInfoResponse)
                })
            }
            (InfoType::File, 10) if self.shared.goes_by(Rule::RefusesRenames) => {
                Reply::refused(NtStatus::ACCESS_DENIED)
            }
            (InfoType::File, 13) if self.shared.goes_by(Rule::KeepsFailedFiles) => {
                Reply::refused(NtStatus::ACCESS_DENIED)
            }
            (InfoType::File, 10) => {
                let replaces = request.buffer.first() == Some(&1);
                let length = u32::from_le_bytes(request.buffer[16..20].try_into().expect("a rename's length"));
                let name = ReadCursor::new(&request.buffer[20..])
                    .read_utf16_le(length as usize)
                    .expect("a rename's name");
                self.rename(id, &name.replace('\\', "/"), replaces)
            }
            (InfoType::File, 13) => self.mark_deleted(id, request.buffer.first() == Some(&1)),
            (InfoType::File, 20) => {
                let end = usize::try_from(buffer.read_u64_le().unwrap_or(0)).expect("a test file fits memory");
                self.on_node(id, |node| match &mut node.data {
                    Some(data) => {
                        data.resize(end, 0);
                        Reply::ok(SetInfoResponse)
                    }
                    None => Reply::refused(NtStatus::FILE_IS_A_DIRECTORY),
                })
            }
            _ => Reply::refused(NtStatus::INVALID_INFO_CLASS),
        }
    }

    fn mark_deleted(&mut self, id: u64, deleted: bool) -> Reply {
        let Some(handle) = self.handles.get_mut(&id) else {
            return Reply::refused(NtStatus::FILE_CLOSED);
        };
        let inside = format!("{}/", handle.path);
        let shares = self.shared.shares.lock_ignore_poison();
        if deleted && shares[&handle.share].keys().any(|path| path.starts_with(&inside)) {
            return Reply::refused(NtStatus::DIRECTORY_NOT_EMPTY);
        }
        handle.delete_on_close = deleted;
        Reply::ok(SetInfoResponse)
    }

    fn rename(&mut self, id: u64, to: &str, replaces: bool) -> Reply {
        let Some(handle) = self.handles.get_mut(&id) else {
            return Reply::refused(NtStatus::FILE_CLOSED);
        };
        let from = std::mem::replace(&mut handle.path, to.to_string());
        let mut shares = self.shared.shares.lock_ignore_poison();
        let tree = shares.get_mut(&handle.share).expect("opened on a share it offers");
        let refusal = if tree.contains_key(to) && !replaces {
            Some(NtStatus::OBJECT_NAME_COLLISION)
        } else if !tree.contains_key(parent_of(to)) {
            Some(NtStatus::OBJECT_PATH_NOT_FOUND)
        } else {
            None
        };
        if let Some(status) = refusal {
            handle.path = from;
            return Reply::refused(status);
        }
        let inside = format!("{from}/");
        let moving: Vec<String> = tree
            .keys()
            .filter(|path| **path == from || path.starts_with(&inside))
            .cloned()
            .collect();
        for path in moving {
            let node = tree.remove(&path).expect("listed a moment ago");
            tree.insert(format!("{to}{}", &path[from.len()..]), node);
        }
        Reply::ok(SetInfoResponse)
    }
}

fn basic_info(node: &Node, out: &mut WriteCursor) {
    for time in [node.created, node.modified, node.modified, node.modified] {
        time.pack(out);
    }
    out.write_u32_le(node.attributes());
    out.write_u32_le(0);
}

fn standard_info(node: &Node, out: &mut WriteCursor) {
    out.write_u64_le(node.size());
    out.write_u64_le(node.size());
    out.write_u32_le(1);
    out.write_u8(0);
    out.write_u8(u8::from(node.data.is_none()));
    out.write_u16_le(0);
}

/// SMB 2.1: no negotiate contexts, no validation round, and guests go unsigned.
fn negotiated(shared: &Shared) -> NegotiateResponse {
    NegotiateResponse {
        security_mode: SecurityMode::new(SecurityMode::SIGNING_ENABLED),
        dialect_revision: Dialect::Smb2_1,
        server_guid: Guid {
            data1: shared.guid.load(Ordering::SeqCst),
            ..Guid::ZERO
        },
        capabilities: Capabilities::new(Capabilities::LARGE_MTU),
        max_transact_size: MAX_IO,
        max_read_size: MAX_IO,
        max_write_size: MAX_IO,
        system_time: EPOCH_2024.0,
        server_start_time: 0,
        security_buffer: Vec::new(),
        negotiate_contexts: Vec::new(),
    }
}

/// NTLM's two rounds: a challenge nobody checks the answer to, then a guest session.
fn signed_in(body: &[u8]) -> Reply {
    const NTLM: &[u8; 8] = b"NTLMSSP\0";
    let answers_a_challenge = body
        .windows(12)
        .any(|window| &window[..8] == NTLM && window[8..12] == 3u32.to_le_bytes());
    let answer = |status, session_flags, security_buffer| {
        Reply::Body(
            status,
            Box::new(SessionSetupResponse {
                session_flags: SessionFlags(session_flags),
                security_buffer,
            }),
        )
    };
    if answers_a_challenge {
        return answer(NtStatus::SUCCESS, SessionFlags::IS_GUEST, Vec::new());
    }
    let mut challenge = NTLM.to_vec();
    challenge.extend_from_slice(&2u32.to_le_bytes());
    // No target name.
    challenge.extend_from_slice(&[0, 0, 0, 0, 56, 0, 0, 0]);
    // Unicode, NTLM, extended session security, target info, 128-bit.
    challenge.extend_from_slice(&0x2088_0201u32.to_le_bytes());
    challenge.extend_from_slice(b"testtest");
    challenge.extend_from_slice(&[0; 8]);
    // Target info: the terminator alone.
    challenge.extend_from_slice(&[4, 0, 4, 0, 56, 0, 0, 0]);
    challenge.extend_from_slice(&[0; 8]);
    challenge.extend_from_slice(&[0; 4]);
    answer(NtStatus::MORE_PROCESSING_REQUIRED, 0, challenge)
}

fn packed(request: &Header, status: NtStatus, body: &dyn Pack) -> Vec<u8> {
    let mut header = Header::new_request(request.command);
    header.flags.set_response();
    header.status = status;
    header.message_id = request.message_id;
    // What the request spent comes back, plus whatever tops the first ones up.
    header.credits = match request.command {
        Command::Negotiate | Command::SessionSetup => CREDIT_WINDOW / 4,
        _ => request.credit_charge.0.max(1),
    };
    header.session_id = SessionId(1);
    header.tree_id = Some(match request.command {
        Command::TreeConnect => TreeId(u32::try_from(request.message_id.0).expect("a test sends few messages") + 1),
        _ => request.tree_id.unwrap_or(TreeId(0)),
    });
    let mut out = WriteCursor::new();
    header.pack(&mut out);
    body.pack(&mut out);
    out.into_inner()
}
