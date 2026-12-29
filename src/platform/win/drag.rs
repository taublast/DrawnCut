//! A file dragged out of the app, into any other one, the way File Explorer does it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use windows::Win32::Foundation::{DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HWND, LPARAM, POINT, POINTL, S_OK, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IDataObject};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropSource, IDropSource_Impl, IDropTarget, IDropTarget_Impl, OleInitialize,
    OleUninitialize, RegisterDragDrop, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, VK_ESCAPE};
use windows::Win32::UI::Shell::{BHID_DataObject, CLSID_DragDropHelper, IDropTargetHelper, IShellItem, SHCreateItemFromParsingName, SHDoDragDrop};
use windows::Win32::UI::WindowsAndMessaging::{IDC_ARROW, LoadCursorW, PostMessageW, SendMessageW, SetCursor, WM_KEYDOWN, WM_LBUTTONUP};
use windows::core::{BOOL, HRESULT, HSTRING, Ref, Result, implement};

/// A file is on its way.
static DRAGGING: AtomicBool = AtomicBool::new(false);

/// A file is over the app's own window.
static OVER_US: AtomicBool = AtomicBool::new(false);

/// Drags the file with the mouse, whose button is down over the app's window, until it is dropped
/// or Esc is pressed. Returns at once: the drag runs on a thread of its own, so what plays goes on.
pub fn drag_file(path: PathBuf) {
    if DRAGGING.swap(true, Relaxed) {
        return;
    }
    // The window's press ends here: the release goes to where the file is dropped.
    if let Some(hwnd) = super::window::main_window() {
        unsafe { SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(LPARAM(0))) };
    }
    let window_thread = unsafe { GetCurrentThreadId() };
    std::thread::spawn(move || {
        if let Err(e) = drag(&path, window_thread, super::mouse_held) {
            eprintln!("drag: {e}");
        }
        DRAGGING.store(false, Relaxed);
    });
}

/// Whether a file is being dragged out now.
pub fn dragging() -> bool {
    DRAGGING.load(Relaxed)
}

/// Esc was pressed: the app's window has the keyboard, the drag gets the key from it.
pub fn cancel_drag() {
    unsafe {
        let drag = GetCapture();
        if !drag.is_invalid() {
            let _ = PostMessageW(Some(drag), WM_KEYDOWN, WPARAM(VK_ESCAPE.0 as usize), LPARAM(0));
        }
    }
}

/// The drag, on this thread, with the mouse and the keyboard of `window_thread`; `held` tells
/// whether the button is still down.
fn drag(path: &Path, window_thread: u32, held: fn() -> bool) -> Result<DROPEFFECT> {
    unsafe {
        OleInitialize(None)?;
        let _ = AttachThreadInput(GetCurrentThreadId(), window_thread, true);
        let source: IDropSource = Source(held).into();
        // A copy or a link, never a move: the file stays where it is.
        let result = data(path).and_then(|data| SHDoDragDrop(None, &data, &source, DROPEFFECT_COPY | DROPEFFECT_LINK));
        let _ = AttachThreadInput(GetCurrentThreadId(), window_thread, false);
        OleUninitialize();
        result
    }
}

/// The file as Explorer hands it over: every format other apps ask for, and its picture under the mouse.
fn data(path: &Path) -> Result<IDataObject> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        item.BindToHandler(None, &BHID_DataObject)
    }
}

/// Drops when the button is let go. It asks the mouse itself: the key state the system hands over
/// is this thread's, and the button went down on the window's.
#[implement(IDropSource)]
struct Source(fn() -> bool);

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, _keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if (self.0)() {
            S_OK
        } else {
            DRAGDROP_S_DROP
        }
    }

    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        // Over the app's own window a drag is only on its way out: no "can't drop here" sign.
        if OVER_US.load(Relaxed) {
            unsafe { SetCursor(LoadCursorW(None, IDC_ARROW).ok()) };
            return S_OK;
        }
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// A dragged file shows its picture under the mouse over the app's window too: the system draws it
/// only where a window takes part in the drag. Nothing is taken here. It replaces the event loop's
/// own target, which takes any file and does nothing with it.
pub(super) fn show_drags_over(hwnd: HWND) -> Result<()> {
    unsafe {
        let _ = RevokeDragDrop(hwnd);
        let picture: IDropTargetHelper = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER)?;
        let target: IDropTarget = Ours(hwnd, picture).into();
        RegisterDragDrop(hwnd, &target)
    }
}

/// The app's own window, for a file over it.
#[implement(IDropTarget)]
struct Ours(HWND, IDropTargetHelper);

impl IDropTarget_Impl for Ours_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        OVER_US.store(true, Relaxed);
        unsafe {
            *effect = DROPEFFECT_NONE;
            self.1.DragEnter(self.0, data.ok()?, &POINT { x: at.x, y: at.y }, DROPEFFECT_NONE)
        }
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        unsafe {
            *effect = DROPEFFECT_NONE;
            self.1.DragOver(&POINT { x: at.x, y: at.y }, DROPEFFECT_NONE)
        }
    }

    fn DragLeave(&self) -> Result<()> {
        OVER_US.store(false, Relaxed);
        unsafe { self.1.DragLeave() }
    }

    fn Drop(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        OVER_US.store(false, Relaxed);
        unsafe {
            *effect = DROPEFFECT_NONE;
            self.1.Drop(data.ok()?, &POINT { x: at.x, y: at.y }, DROPEFFECT_NONE)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    use windows::Win32::System::Ole::*;
    use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::{Ref, w};

    /// The button is let go.
    static LET_GO: AtomicBool = AtomicBool::new(false);

    thread_local! {
        static DROPPED: RefCell<Option<(PathBuf, DROPEFFECT)>> = const { RefCell::new(None) };
    }

    #[implement(IDropTarget)]
    struct Target;

    impl IDropTarget_Impl for Target_Impl {
        fn DragEnter(&self, _data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
            unsafe { *effect &= DROPEFFECT_COPY };
            Ok(())
        }

        fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, _at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
            unsafe { *effect &= DROPEFFECT_COPY };
            Ok(())
        }

        fn DragLeave(&self) -> Result<()> {
            Ok(())
        }

        fn Drop(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, _at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
            unsafe {
                let files = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
                let mut medium = data.ok()?.GetData(&files)?;
                let mut name = [0u16; 1024];
                let n = DragQueryFileW(HDROP(medium.u.hGlobal.0), 0, Some(&mut name)) as usize;
                ReleaseStgMedium(&mut medium);
                DROPPED.set(Some((PathBuf::from(String::from_utf16_lossy(&name[..n])), *effect)));
                *effect &= DROPEFFECT_COPY;
            }
            Ok(())
        }
    }

    unsafe extern "system" fn plain(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, w, l) }
    }

    /// Real drags from another thread onto a small window put under the mouse for a moment: another
    /// app's window gets the file, as a copy; Esc drops nothing; the app's own window shows the
    /// file's picture and takes nothing. This thread goes on meanwhile. The mouse is not touched.
    #[test]
    #[ignore]
    fn a_file_is_dropped_in_another_window() {
        let file = std::env::temp_dir().join("DrawnCut drag \u{e9}.txt");
        std::fs::write(&file, "x").unwrap();

        let (result, dropped, _) = drag_onto_a_window(&file, false, false);
        let (got, allowed) = dropped.expect("nothing dropped");
        assert_eq!((result, &got), (DROPEFFECT_COPY, &file));
        assert_eq!(allowed & DROPEFFECT_MOVE, DROPEFFECT_NONE, "never moved");

        let (result, dropped, _) = drag_onto_a_window(&file, true, false);
        assert_eq!((result, dropped), (DROPEFFECT_NONE, None));

        let (result, dropped, picture) = drag_onto_a_window(&file, false, true);
        assert_eq!((result, dropped), (DROPEFFECT_NONE, None));
        assert!(picture, "no picture over the app's own window");
        assert!(!OVER_US.load(Relaxed));
        let _ = std::fs::remove_file(file);
    }

    /// The system's window with the dragged file's picture is up, at the mouse.
    fn picture_shows(at: POINT) -> bool {
        unsafe {
            let Ok(hwnd) = FindWindowW(w!("SysDragImage"), None) else { return false };
            let mut r = windows::Win32::Foundation::RECT::default();
            let _ = GetWindowRect(hwnd, &mut r);
            println!("picture {r:?} at {at:?}, visible {}", IsWindowVisible(hwnd).as_bool());
            IsWindowVisible(hwnd).as_bool() && r.left <= at.x && at.x <= r.right && r.top <= at.y && at.y <= r.bottom
        }
    }

    fn drag_onto_a_window(file: &Path, escape: bool, ours: bool) -> (DROPEFFECT, Option<(PathBuf, DROPEFFECT)>, bool) {
        unsafe {
            OleInitialize(None).unwrap();
            LET_GO.store(false, Relaxed);
            let mut at = POINT::default();
            GetCursorPos(&mut at).unwrap();
            let class = WNDCLASSW { lpfnWndProc: Some(plain), lpszClassName: w!("DrawnCutDropTest"), ..Default::default() };
            RegisterClassW(&class);
            let style = WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            let hwnd = CreateWindowExW(style, class.lpszClassName, w!(""), WS_POPUP, at.x - 30, at.y - 30, 60, 60, None, None, None, None).unwrap();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            if ours {
                show_drags_over(hwnd).unwrap();
            } else {
                let target: IDropTarget = Target.into();
                RegisterDragDrop(hwnd, &target).unwrap();
            }
            let (thread, path) = (GetCurrentThreadId(), file.to_owned());
            let dragging = std::thread::spawn(move || drag(&path, thread, || !LET_GO.load(Relaxed)).unwrap());
            let (start, mut turns, mut picture) = (Instant::now(), 0, false);
            while !dragging.is_finished() && start.elapsed() < Duration::from_secs(8) {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                // The drag looks at the mouse when a message says it moved.
                let mover = GetCapture();
                if turns == 38 {
                    picture = picture_shows(at);
                }
                if turns == 40 && escape {
                    cancel_drag();
                } else if !mover.is_invalid() {
                    let mut p = at;
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(mover, &mut p);
                    let p = LPARAM(((p.y as u16 as u32) << 16 | p.x as u16 as u32) as i32 as isize);
                    let released = turns >= 40 && !escape;
                    LET_GO.store(released, Relaxed);
                    let _ = PostMessageW(Some(mover), if released { WM_LBUTTONUP } else { WM_MOUSEMOVE }, WPARAM(0), p);
                }
                turns += 1;
                std::thread::sleep(Duration::from_millis(5));
            }
            let finished = dragging.is_finished();
            let _ = RevokeDragDrop(hwnd);
            let _ = DestroyWindow(hwnd);
            assert!(finished, "the drag never ended");
            let mut now = POINT::default();
            let _ = GetCursorPos(&mut now);
            assert!((now.x - at.x).abs() < 30 && (now.y - at.y).abs() < 30, "the mouse was moved away: run it again");
            println!("{turns} turns of this thread in {} ms", start.elapsed().as_millis());
            (dragging.join().unwrap(), DROPPED.take(), picture)
        }
    }
}
