//! How deep the calling thread's stack has ever gone. Windows commits a stack page by page as it's
//! first touched and never takes one back, so the committed part is the high-water mark, for free.

use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_GUARD, VirtualQuery};
use windows_sys::Win32::System::Threading::GetCurrentThreadStackLimits;

use crate::platform::StackUse;

pub(crate) fn stack_use() -> Option<StackUse> {
    let (mut low, mut high) = (0usize, 0usize);
    // SAFETY: both are valid places for the call to write this thread's own stack bounds.
    unsafe { GetCurrentThreadStackLimits(&mut low, &mut high) };
    // From the bottom up, the reserve is untouched address space, then the guard pages, then what's
    // been committed, all the way to the top.
    let mut address = low;
    while address < high {
        let mut region = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: a query of this thread's own stack range into a correctly sized struct; it reads
        // no memory at `address`.
        let answered = unsafe { VirtualQuery(address as *const _, &mut region, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if answered == 0 || region.RegionSize == 0 {
            return None;
        }
        if region.State == MEM_COMMIT && region.Protect & PAGE_GUARD == 0 {
            return Some(StackUse {
                peak: high - address,
                reserve: high - low,
            });
        }
        address = region.BaseAddress as usize + region.RegionSize;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deep_frame_raises_the_peak_and_it_stays_up() {
        const STACK: usize = 1024 * 1024;
        const FRAME: usize = 256 * 1024;

        #[inline(never)]
        fn deep_frame() {
            // Mutable, or the array is promoted to a static and never touches the stack.
            let mut frame = [1u8; FRAME];
            std::hint::black_box(&mut frame);
        }

        let (before, after) = std::thread::Builder::new()
            .stack_size(STACK)
            .spawn(|| {
                let before = stack_use().expect("a thread can read its own stack");
                deep_frame();
                (before, stack_use().expect("a thread can read its own stack"))
            })
            .expect("the thread starts")
            .join()
            .expect("the thread ends without a panic");

        assert!(before.reserve >= STACK, "{before:?}");
        assert!(before.peak < FRAME, "{before:?}");
        assert!(after.peak >= FRAME, "the frame is over, its pages stay: {after:?}");
        assert!(after.peak < after.reserve, "{after:?}");
    }
}
