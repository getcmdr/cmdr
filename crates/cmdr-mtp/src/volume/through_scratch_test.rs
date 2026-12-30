//! A copy within one phone (#2661): it ends, keeps the date, reports the whole trip, cancels at
//! either half, and leaves no scratch file. The last cells are the promise under all of it: an
//! upload fed from its own phone never waits for itself.

use std::ops::ControlFlow;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use cmdr_fs::app_path;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::scratch::TempScratch;
use cmdr_fs::volume::{StreamLength, StreamWriteProgress, StreamWritten, Volume, VolumeError, WriteMode};

use crate::connection::MtpConnectionManager;
use crate::connection::no_device_events;
use crate::testing::{ConnectedDevice, connect_fixture, device_lock, recording_registrar, volume_for};
use crate::virtual_device::VirtualDeviceFixture;
use crate::volume::MtpVolume;

const SIZE: usize = 300_001;

fn payload() -> Vec<u8> {
    (0..SIZE).map(|i| ((i * 31 + 7) % 251) as u8).collect()
}

/// A phone holding `/blob.bin`, over a host with `room` bytes of scratch space.
struct Phone {
    device: ConnectedDevice,
    manager: Arc<MtpConnectionManager>,
    volume: MtpVolume,
    room: Arc<TempScratch>,
    scratch: TestDir,
}

impl Phone {
    async fn with_room(fixture: VirtualDeviceFixture, room: u64) -> Self {
        let blob = fixture.root().join("internal/blob.bin");
        std::fs::write(&blob, payload()).expect("seed");
        std::fs::File::options()
            .write(true)
            .open(&blob)
            .and_then(|file| file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_500_000_000)))
            .expect("an old date");
        crate::virtual_device::rescan_virtual_device();
        let scratch = TestDir::new("mtp-through-scratch");
        let room = Arc::new(TempScratch::new(scratch.to_path_buf(), room));
        let host = VolumeHost::builder().scratch(Arc::clone(&room) as Arc<_>).build();
        let manager = MtpConnectionManager::new(host, no_device_events(), recording_registrar());
        let device = connect_fixture(&manager, fixture).await;
        let volume = volume_for(&manager, &device, Some("/Documents")).await;
        Self {
            device,
            manager,
            volume,
            room,
            scratch,
        }
    }

    async fn new() -> Self {
        Self::with_room(crate::virtual_device::setup_virtual_mtp_device(), 1 << 30).await
    }

    /// Copies `/blob.bin` to `/Documents/copy.bin`, failing rather than hanging when it waits
    /// for itself.
    async fn copy(
        &self,
        on_progress: &(dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Result<StreamWritten, VolumeError> {
        let stream = self
            .volume
            .open_read_stream(app_path!("/blob.bin"))
            .await
            .expect("opens");
        self.write(stream, on_progress).await
    }

    async fn write(
        &self,
        stream: Box<dyn cmdr_fs::volume::VolumeReadStream>,
        on_progress: &(dyn Fn(StreamWriteProgress) -> ControlFlow<()> + Sync),
    ) -> Result<StreamWritten, VolumeError> {
        let write = self.volume.write_from_stream(
            app_path!("/Documents/copy.bin"),
            WriteMode::CreateNew,
            StreamLength::Known(SIZE as u64),
            stream,
            on_progress,
        );
        // allowed-dropping-timeout: a virtual device, and only a copy that hangs ever gets here
        tokio::time::timeout(Duration::from_secs(5), write)
            .await
            .expect("the copy waits for the phone it holds")
    }

    fn on_disk(&self, name: &str) -> std::path::PathBuf {
        self.device.root().join("internal").join(name)
    }

    /// Nothing of the copy is left, here or on the phone, and the phone still answers.
    async fn assert_clean_and_usable(&self) {
        assert_eq!(entries(&self.scratch), 0, "the scratch file is gone");
        assert_eq!(self.room.reserved_bytes(), 0);
        assert!(
            !self.on_disk("Documents/copy.bin").exists(),
            "no part of it on the phone"
        );
        assert_eq!(
            std::fs::read(self.on_disk("blob.bin")).expect("the original"),
            payload()
        );
        // allowed-dropping-timeout: as above
        tokio::time::timeout(
            Duration::from_secs(5),
            self.volume.list_directory(app_path!("/Music"), None),
        )
        .await
        .expect("the phone answers")
        .expect("and lists");
    }

    async fn unplugged(self) {
        self.device.teardown(&self.manager).await;
    }
}

fn entries(dir: &Path) -> usize {
    cmdr_fs::dir_read::read_dir(dir).expect("lists").count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_copied_within_the_phone_lands_whole_with_its_date() {
    let _guard = device_lock().await;
    let phone = Phone::new().await;
    let seen = Mutex::new(Vec::new());

    phone
        .copy(&|progress| {
            seen.lock_ignore_poison().push(progress.bytes_written);
            ControlFlow::Continue(())
        })
        .await
        .expect("copies");

    let copy = phone.on_disk("Documents/copy.bin");
    assert_eq!(std::fs::read(&copy).expect("the copy"), payload());
    let date = |path: &Path| std::fs::metadata(path).and_then(|m| m.modified()).expect("a date");
    assert_eq!(date(&copy), date(&phone.on_disk("blob.bin")));
    assert_eq!(phone.room.reservations(), 1);
    assert_eq!(entries(&phone.scratch), 0, "the scratch file is gone");

    let seen = seen.lock_ignore_poison().clone();
    assert!(seen.is_sorted(), "the bar never steps back: {seen:?}");
    assert!(seen.contains(&(SIZE as u64 / 2)), "reading is the first half: {seen:?}");
    assert_eq!(seen.last(), Some(&(SIZE as u64)), "and it ends full");
    phone.unplugged().await;
}

/// Without partial reads the open itself holds the phone until the file's last byte.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_phone_that_reads_only_whole_files_copies_too() {
    let _guard = device_lock().await;
    let fixture = crate::virtual_device::setup_virtual_mtp_device_without_partial_reads();
    let phone = Phone::with_room(fixture, 1 << 30).await;
    phone.copy(&|_| ControlFlow::Continue(())).await.expect("copies");
    assert_eq!(
        std::fs::read(phone.on_disk("Documents/copy.bin")).expect("the copy"),
        payload()
    );
    phone.unplugged().await;
}

/// `Break` at the first report past `after` bytes: 0 stops the read, over half stops the upload.
async fn cancelled_past(fixture: VirtualDeviceFixture, after: u64) {
    let phone = Phone::with_room(fixture, 1 << 30).await;
    let last = AtomicU64::new(0);
    let outcome = phone
        .copy(&|progress| {
            last.store(progress.bytes_written, Ordering::SeqCst);
            if progress.bytes_written > after {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .await;
    assert!(matches!(outcome, Err(VolumeError::Cancelled(_))), "{outcome:?}");
    assert!(last.load(Ordering::SeqCst) > after);
    phone.assert_clean_and_usable().await;
    phone.unplugged().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_while_reading_leaves_nothing() {
    let _guard = device_lock().await;
    cancelled_past(crate::virtual_device::setup_virtual_mtp_device(), 0).await;
    cancelled_past(
        crate::virtual_device::setup_virtual_mtp_device_without_partial_reads(),
        0,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_while_uploading_leaves_nothing() {
    let _guard = device_lock().await;
    cancelled_past(crate::virtual_device::setup_virtual_mtp_device(), SIZE as u64 / 2).await;
}

/// The room is checked before a byte is read, and the answer blames this computer's disk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn too_little_room_here_refuses_before_reading() {
    let _guard = device_lock().await;
    let phone = Phone::with_room(crate::virtual_device::setup_virtual_mtp_device(), 1000).await;
    let reports = AtomicU64::new(0);
    let outcome = phone
        .copy(&|_| {
            reports.fetch_add(1, Ordering::SeqCst);
            ControlFlow::Continue(())
        })
        .await;
    assert!(
        matches!(
            outcome,
            Err(VolumeError::NoRoomOnThisComputer { required, available: 1000, .. }) if required == SIZE as u64
        ),
        "{outcome:?}"
    );
    assert_eq!(reports.load(Ordering::SeqCst), 0);
    phone.assert_clean_and_usable().await;
    phone.unplugged().await;
}

/// A source that breaks partway, or ends short, fails the copy and leaves nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_that_breaks_leaves_nothing() {
    let _guard = device_lock().await;
    let phone = Phone::new().await;
    for ends_short in [true, false] {
        let outcome = phone
            .write(
                Box::new(Breaks {
                    lane: phone.volume.lane_key(),
                    ends_short,
                    handed_out: false,
                }),
                &|_| ControlFlow::Continue(()),
            )
            .await;
        if ends_short {
            assert!(matches!(outcome, Err(VolumeError::SourceChanged(_))), "{outcome:?}");
        } else {
            assert!(
                matches!(outcome, Err(VolumeError::DeviceDisconnected(_))),
                "{outcome:?}"
            );
        }
        phone.assert_clean_and_usable().await;
    }
    phone.unplugged().await;
}

/// A stream off the phone with 10 bytes, then its end or a drop.
struct Breaks {
    lane: cmdr_fs::volume::LaneKey,
    ends_short: bool,
    handed_out: bool,
}

impl cmdr_fs::volume::VolumeReadStream for Breaks {
    fn next_chunk(
        &mut self,
    ) -> std::pin::Pin<Box<dyn Future<Output = Option<Result<Vec<u8>, VolumeError>>> + Send + '_>> {
        Box::pin(async move {
            if !std::mem::replace(&mut self.handed_out, true) {
                return Some(Ok(vec![1; 10]));
            }
            (!self.ends_short).then(|| Err(VolumeError::DeviceDisconnected("unplugged".into())))
        })
    }

    fn total_size(&self) -> StreamLength {
        StreamLength::Known(SIZE as u64)
    }

    fn bytes_read(&self) -> u64 {
        0
    }

    fn modified_at(&self) -> Option<std::time::SystemTime> {
        None
    }

    fn reads_through(&self) -> Option<cmdr_fs::volume::LaneKey> {
        Some(self.lane.clone())
    }
}

/// Another device's bytes, or a local file's, go straight up: no scratch file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_from_elsewhere_takes_no_scratch() {
    let _guard = device_lock().await;
    let phone = Phone::new().await;
    let elsewhere = cmdr_fs::volume::InMemoryVolume::new("Elsewhere");
    elsewhere
        .create_file(app_path!("/blob.bin"), &payload())
        .await
        .expect("seed");
    let stream = elsewhere.open_read_stream(app_path!("/blob.bin")).await.expect("opens");
    phone
        .write(stream, &|_| ControlFlow::Continue(()))
        .await
        .expect("copies");
    assert_eq!(phone.room.reservations(), 0);
    phone.unplugged().await;
}
