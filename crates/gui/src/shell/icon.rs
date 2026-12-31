use windows_sys::Win32::{
    Foundation::HWND,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        WindowsAndMessaging::{
            LoadImageW, SendMessageW, ICON_BIG, ICON_SMALL, IMAGE_ICON, SM_CXICON, SM_CXSMICON,
            WM_SETICON,
        },
    },
};

// The application has one top-level window. Both sizes come from the same
// executable resource used by Explorer, without a second Slint image.
pub(super) fn install(hwnd: HWND) {
    // SAFETY: called once on the UI thread after show(), with the live winit HWND.
    // The icons must outlive this call. Keep both for the lifetime of the process,
    // when Windows releases them. LR_SHARED can reuse the wrong size for one ID.
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        let dpi = GetDpiForWindow(hwnd);
        if module.is_null() || dpi == 0 {
            return;
        }
        for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            let size = GetSystemMetricsForDpi(metric, dpi);
            // MAKEINTRESOURCEW(101), defined in app.rc.
            let icon = LoadImageW(module, 101usize as *const u16, IMAGE_ICON, size, size, 0);
            if !icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, kind as usize, icon as isize);
            }
        }
    }
}
