use super::Mark;

pub(super) fn markup(mark: Mark) -> &'static str {
    match mark {
        Mark::Settings => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="#000"/><g stroke="#000" stroke-width="1.25"><circle cx="8" cy="8" r="1.9"/></g></mask></defs><g mask="url(#h)"><g fill="currentColor" stroke-width="1"><path d="M6.24 3.75L6.94 1.59L9.06 1.59L9.76 3.75L10.80 4.35L13.02 3.88L14.08 5.71L12.56 7.40L12.56 8.60L14.08 10.29L13.02 12.12L10.80 11.65L9.76 12.25L9.06 14.41L6.94 14.41L6.24 12.25L5.20 11.65L2.98 12.12L1.92 10.29L3.44 8.60L3.44 7.40L1.92 5.71L2.98 3.88L5.20 4.35Z"/></g></g></svg>"##
        }
        Mark::Notifications => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/></mask></defs><g mask="url(#h)" fill="currentColor"><path d="M3 7a5 5 0 0 1 10 0v3l2 2H1l2-2z"/><path d="M6 13h4a2 2 0 0 1-4 0z"/></g></svg>"##
        }
        Mark::AddShortcut => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M4 1h5a3 3 0 0 1 3 3v3.5A4.5 4.5 0 0 0 7.5 12H4a3 3 0 0 1-3-3V4a3 3 0 0 1 3-3ZM7 3v1.75A3.5 3.5 0 0 0 3.5 8.25v1.5H5v-1.5a2 2 0 0 1 2-2V8l2.75-2.5Z"/><path d="M12 9.5v5M9.5 12h5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/></svg>"##
        }
        Mark::Shortcuts => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="#000"><path d="M9.5 3.5L12.5 6.5 9.5 9.5z"/></g><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M5 11.5v-2a3 3 0 0 1 3-3h1.5"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="1" y="1" width="14" height="14" rx="3.5"/></g></svg>"##
        }
        Mark::AddHotkey => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M3 2h7a2 2 0 0 1 2 2v3.5A4.5 4.5 0 0 0 7.5 12H3a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2ZM7.9 2.9 4.2 8h2.1l-.9 3.1 3.8-5.2H7.1Z"/><path d="M12 9.5v5M9.5 12h5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/></svg>"##
        }
        Mark::Hotkeys => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="#000"><path d="M9.5 3L5 9L7.5 9L6.5 13L11 7L8.5 7Z"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="1" y="2" width="14" height="12" rx="2.5"/></g></svg>"##
        }
        Mark::Updates => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/></mask></defs><g mask="url(#h)" fill="currentColor"><path d="M13.071 6.641A5.25 5.25 0 0 0 3.978 4.625" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M2.254 3.179L5.702 6.071L2.21 6.732Z"/><path d="M2.929 9.359A5.25 5.25 0 0 0 12.022 11.375" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M13.746 12.821L10.298 9.929L13.79 9.268Z"/></g></svg>"##
        }
        Mark::LinkedDevices => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="#000"><rect x="2" y="4" width="6.5" height="4.5"/></g><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M12.1 5.25h1.3"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="1" y="3" width="8.5" height="6.5" rx="1"/><rect x="4.5" y="9.5" width="1.5" height="2"/><rect x="2.75" y="11.25" width="5" height="1.5" rx=".75"/><rect x="10.5" y="3" width="4.5" height="10.5" rx="1"/></g></svg>"##
        }
        Mark::Profiles => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="#000"><circle cx="5.5" cy="7" r="1.5"/></g><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 10.5c.5-.7 1.1-1 2-1s1.5.3 2 1"/><path d="M9.5 6.5h3M9.5 9h2"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="1" y="3" width="14" height="10" rx="2"/></g></svg>"##
        }
        Mark::Plugins => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="#000"><circle cx="4.8" cy="10" r="2"/><rect x="2" y="9" width="3" height="2"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="3" y="5" width="10" height="10" rx="2.5"/><circle cx="8" cy="3" r="2"/><rect x="7" y="4" width="2" height="2"/></g></svg>"##
        }
        Mark::AltTab => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="#000"/><g stroke="#000" stroke-width="1.25"><path d="M5.5 9h9"/></g></mask></defs><g mask="url(#h)"><g fill="currentColor" stroke-width="1"><rect x="5.5" y="6.5" width="9" height="7" rx="1.5"/></g></g><g stroke-width="1.25"><path d="M5.5 9.5h-3a1 1 0 0 1-1-1v-5a1 1 0 0 1 1-1h7a1 1 0 0 1 1 1v3"/></g></svg>"##
        }
        Mark::Bluetooth => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><g stroke-width="1.5"><path d="M4 5l7 6-3.5 3.5v-13L11 5l-7 6"/></g></svg>"##
        }
        Mark::CliSessionsNext => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M1 2h10v12H1ZM3 5.6 5.4 8 3 10.4l1.2 1.2L7.8 8 4.2 4.4Z"/><path d="M12.5 4.5 15.75 8l-3.25 3.5Z"/></svg>"##
        }
        Mark::CliSessionsSnapshot => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M2.5 4H5l1-2h4l1 2h2.5A1.5 1.5 0 0 1 15 5.5v7a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 1 12.5v-7A1.5 1.5 0 0 1 2.5 4ZM4.75 9a3.25 3.25 0 1 0 6.5 0 3.25 3.25 0 1 0-6.5 0Z"/><circle cx="8" cy="9" r="1.7"/></svg>"##
        }
        Mark::CliSessionsSwitchboard => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path d="M4 1h8v4H4ZM1 11h6v4H1Zm8 0h6v4H9Z"/><path fill="none" stroke="currentColor" stroke-width="1.6" d="M8 5v3M4 11V8h8v3"/></svg>"##
        }
        Mark::CliSessionsSettings => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M3 1h10a2 2 0 0 1 2 2v6.5H1V3a2 2 0 0 1 2-2Zm.1 2.9L4.9 5.7 3.1 7.5l1 1L7 5.7 4.1 2.9ZM8 7v1.4h4V7Z"/><rect x="1" y="12" width="14" height="1.75" rx=".875"/><circle cx="10.5" cy="12.875" r="2.4"/></svg>"##
        }
        Mark::CliSessions => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 6l2 2-2 2"/><path d="M7.5 10h3"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="1" y="2" width="14" height="12" rx="2"/></g></svg>"##
        }
        Mark::ClipboardSettings => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M5 3V2a1.5 1.5 0 0 1 1.5-1.5h3A1.5 1.5 0 0 1 11 2v1h1.5A1.5 1.5 0 0 1 14 4.5v5H2v-5A1.5 1.5 0 0 1 3.5 3Zm1.5 0h3V1.75h-3ZM5 5.5V7h6V5.5Z"/><rect x="1" y="12" width="14" height="1.75" rx=".875"/><circle cx="10.5" cy="12.875" r="2.4"/></svg>"##
        }
        Mark::Clipboard => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M5.5 7.5h5M5.5 10h5M5.5 12.5h3"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="2" y="3" width="12" height="12" rx="2"/></g><g fill="currentColor"><g fill="none" stroke="currentColor" stroke-width="1.25"><rect x="5.5" y="1.5" width="5" height="3" rx="1"/></g></g></svg>"##
        }
        Mark::Controllers => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="#000"><circle cx="11.5" cy="4.9" r=".75"/><circle cx="11.5" cy="8.1" r=".75"/><circle cx="9.9" cy="6.5" r=".75"/><circle cx="13.1" cy="6.5" r=".75"/></g><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 5v3M3 6.5h3"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><path d="M4 3h8a3 3 0 0 1 2.9 2.3l1 5c.3 1.6-1.6 2.7-2.8 1.6L10.5 9.5h-5l-2.6 2.4c-1.2 1.1-3.1 0-2.8-1.6l1-5A3 3 0 0 1 4 3z"/></g></svg>"##
        }
        Mark::Display => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="#000"/><g stroke="#000" stroke-width="1.25"><circle cx="8" cy="7" r="2"/><path d="M8 5v4" stroke-width="0"/></g><path fill="#000" stroke="none" d="M8 5a2 2 0 0 1 0 4z"/></mask></defs><g mask="url(#h)"><g fill="currentColor" stroke-width="1"><rect x="1.5" y="2.5" width="13" height="9" rx="1.5"/></g></g><g stroke-width="1.25"><path d="M5 14.5h6"/><path d="M8 11.5v3"/></g></svg>"##
        }
        Mark::IdeCheckout => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><g stroke="currentColor" stroke-width="1.75" fill="none"><path d="M4.5 4v8m0 0c0-5 7-1.5 7-6.75"/><circle cx="4.5" cy="3" r="1.5"/><circle cx="11.5" cy="4.5" r="1.5"/><circle cx="4.5" cy="13" r="1.5"/></g></svg>"##
        }
        Mark::ExplorerSettings => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M1 2.5A1.5 1.5 0 0 1 2.5 1h3L7 2.5h6.5A1.5 1.5 0 0 1 15 4v5.5H1ZM10.75 4 7 5.4 5.25 8.5 9 7.1Z"/><rect x="1" y="12" width="14" height="1.75" rx=".875"/><circle cx="10.5" cy="12.875" r="2.4"/></svg>"##
        }
        Mark::Explorer => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="#000"/><g stroke="#000" stroke-width="1.25"><path d="M10.5 6.5l-1.5 3-3 1.5 1.5-3z"/></g></mask></defs><g mask="url(#h)"><g fill="currentColor" stroke-width="1"><path d="M1.5 12.5v-9a1 1 0 0 1 1-1h3l1.5 1.5h6.5a1 1 0 0 1 1 1v7.5a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1z"/></g></g></svg>"##
        }
        Mark::ImageViewer => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M2.5 1.5h11a1.5 1.5 0 0 1 1.5 1.5v7a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 1 10V3a1.5 1.5 0 0 1 1.5-1.5ZM2.5 10 6 5.2 9 9l1.8-2.1 2.7 3.1ZM10 4.6a1.25 1.25 0 1 0 2.5 0 1.25 1.25 0 0 0-2.5 0Z"/><rect x="3" y="12.75" width="10" height="1.75" rx=".875"/></svg>"##
        }
        Mark::Input => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="#000"/><g stroke="#000" stroke-width="1.25"><path d="M7.5 4v2.5"/></g></mask></defs><g mask="url(#h)"><g fill="currentColor" stroke-width="1"><rect x="4.5" y="1.5" width="6" height="13" rx="3"/></g></g></svg>"##
        }
        Mark::KeyRemap => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="#000"><rect x="4" y="2" width="1" height="1"/><rect x="3" y="3" width="1" height="1"/><rect x="5" y="3" width="1" height="1"/><rect x="3" y="4" width="1" height="1"/><rect x="4" y="4" width="1" height="1"/><rect x="5" y="4" width="1" height="1"/><rect x="3" y="5" width="1" height="1"/><rect x="5" y="5" width="1" height="1"/><rect x="3" y="6" width="1" height="1"/><rect x="5" y="6" width="1" height="1"/><rect x="10" y="9" width="1" height="1"/><rect x="11" y="9" width="1" height="1"/><rect x="12" y="9" width="1" height="1"/><rect x="12" y="10" width="1" height="1"/><rect x="11" y="11" width="1" height="1"/><rect x="10" y="12" width="1" height="1"/><rect x="10" y="13" width="1" height="1"/><rect x="11" y="13" width="1" height="1"/><rect x="12" y="13" width="1" height="1"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="1" y="1" width="7" height="7" rx="1.25"/><rect x="8" y="8" width="7" height="7" rx="1.25"/></g><g fill="currentColor"><g fill="none" stroke="currentColor" stroke-width="1"><path d="M9 2.5h2.5a2 2 0 0 1 2 2V5"/><path d="M7 13.5H4.5a2 2 0 0 1-2-2V11"/></g><path d="M11.5 5h4l-2 2z"/><path d="M4.5 11H.5l2-2z"/></g></svg>"##
        }
        Mark::Launcher => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M4 6.5L5.5 8 4 9.5"/><path d="M7.75 6.75v2.5"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="1" y="4" width="14" height="8" rx="3"/></g></svg>"##
        }
        Mark::Lights => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="#000"/><g stroke="#000" stroke-width="1.25"></g></mask></defs><g mask="url(#h)"><g fill="currentColor" stroke-width="1"><path d="M5.5 10.3a4.5 4.5 0 1 1 4 0c-.3.3-.5.7-.5 1.2v.5H6v-.5c0-.5-.2-.9-.5-1.2z"/></g></g><g stroke-width="1.25"><path d="M6 14.5h3"/></g></svg>"##
        }
        Mark::MemorySettings => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path d="M7.25 9.5H4A3 3 0 0 1 2.3 4a3 3 0 0 1 4.95-2.3v2.55H5v1.3h2.25Zm1.5 0H12A3 3 0 0 0 13.7 4a3 3 0 0 0-4.95-2.3v2.55H11v1.3H8.75Z"/><rect x="1" y="12" width="14" height="1.75" rx=".875"/><circle cx="10.5" cy="12.875" r="2.4"/></svg>"##
        }
        Mark::Memory => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="#000"><rect x="7.5" y="1" width="1" height="14"/></g><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M0 6H5.7M16 6H10.3M0 8.5H3.9M16 8.5H12.1M0 11H4.4M16 11H11.6"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><circle cx="5.3" cy="4.9" r="3"/><circle cx="10.7" cy="4.9" r="3"/><circle cx="3.6" cy="8.4" r="2.6"/><circle cx="12.4" cy="8.4" r="2.6"/><circle cx="5" cy="11.3" r="2.4"/><circle cx="11" cy="11.3" r="2.4"/><circle cx="8" cy="11.8" r="2.4"/><rect x="4" y="4" width="8" height="8"/></g></svg>"##
        }
        Mark::Performance => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M2.1 13a7 7 0 1 1 11.8 0H2.1ZM3.2 9a4.8 4.8 0 0 1 9.6 0v.5h-1.6V9a3.2 3.2 0 0 0-6.4 0v.5H3.2ZM6.7 10.1a1.4 1.4 0 1 0 2.7.6l.45-3.85Z"/></svg>"##
        }
        Mark::OsThemes => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="#000"/><g stroke="#000" stroke-width="1.25"></g><circle fill="#000" stroke="none" cx="4.7" cy="7.6" r="1"/><circle fill="#000" stroke="none" cx="6.3" cy="4.6" r="1"/><circle fill="#000" stroke="none" cx="9.6" cy="4.4" r="1"/><circle fill="#000" stroke="none" cx="12" cy="6.8" r="1"/></mask></defs><g mask="url(#h)"><g fill="currentColor" stroke-width="1"><path d="M8 1.5a6.5 6.5 0 0 0 0 13c.7 0 1.2-.5 1.2-1.1 0-.3-.1-.6-.3-.8-.2-.3-.3-.5-.3-.8 0-.7.5-1.2 1.2-1.2h1.4a3.9 3.9 0 0 0 3.8-3.9C15 3.8 11.9 1.5 8 1.5z"/></g></g></svg>"##
        }
        Mark::Pointz => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M4.5 3.5h3M4.5 6h3"/></g><g fill="#000" stroke="#000"><path stroke-width="2" stroke-linejoin="round" d="M9.00 6.00L9.00 13.35L10.79 11.67L12.04 14.40L13.30 13.77L12.04 11.14L14.36 10.94Z"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="2" y="1" width="8" height="13" rx="1.5"/></g><g fill="currentColor"><path d="M9.00 6.00L9.00 13.35L10.79 11.67L12.04 14.40L13.30 13.77L12.04 11.14L14.36 10.94Z"/></g></svg>"##
        }
        Mark::RemoveAppSettings => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M6 1h4v1.5h4v1.6H2V2.5h4ZM3 5.25h10l-.6 4.25H3.6Zm3 1v2.3h1.2v-2.3Zm2.8 0v2.3H10v-2.3Z"/><rect x="1" y="12" width="14" height="1.75" rx=".875"/><circle cx="10.5" cy="12.875" r="2.4"/></svg>"##
        }
        Mark::RemoveApp => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M6.25 8v4.5M9.75 8v4.5"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="2" y="3" width="12" height="1.75" rx=".85"/><rect x="6" y="1" width="4" height="3" rx="1"/><path d="M2.5 5.75h11l-1.1 8.1a1.3 1.3 0 0 1-1.3 1.15H4.9a1.3 1.3 0 0 1-1.3-1.15z"/></g></svg>"##
        }
        Mark::Template => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path d="M2.5 1h11A1.5 1.5 0 0 1 15 2.5V5H1V2.5A1.5 1.5 0 0 1 2.5 1ZM1 6.5h4V15H2.5A1.5 1.5 0 0 1 1 13.5Z"/><rect x="7.25" y="7.25" width="7" height="7" rx="1" fill="none" stroke="currentColor" stroke-width="1.5" stroke-dasharray="2.3 1"/></svg>"##
        }
        Mark::Session => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="#000"/><g stroke="#000" stroke-width="1.25"><path d="M7.5 10v2"/></g></mask></defs><g mask="url(#h)"><g fill="currentColor" stroke-width="1"><rect x="2.5" y="7.5" width="10" height="7" rx="1.5"/></g></g><g stroke-width="1.25"><path d="M4.5 7.5V5a3 3 0 0 1 6 0v2.5"/></g></svg>"##
        }
        Mark::UpdateManager => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path d="M6.7 1h2.6v5H13l-5 5-5-5h3.7zM1 9h2v3.5h10V9h2v4a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 1 13Z"/></svg>"##
        }
        Mark::Shot => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="#000"/><g stroke="#000" stroke-width="1.25"></g></mask></defs><g mask="url(#h)"><g fill="currentColor" stroke-width="1"><circle cx="8" cy="8" r="2.5"/></g></g><g stroke-width="1.25"><path d="M1.5 5V3a1.5 1.5 0 0 1 1.5-1.5h2M11 1.5h2A1.5 1.5 0 0 1 14.5 3v2M14.5 11v2a1.5 1.5 0 0 1-1.5 1.5h-2M5 14.5H3A1.5 1.5 0 0 1 1.5 13v-2"/></g></svg>"##
        }
        Mark::Sound => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="#000"/><g stroke="#000" stroke-width="1.25"></g></mask></defs><g mask="url(#h)"><g fill="currentColor" stroke-width="1"><path d="M1.5 5.5h2.5l3.5-3v11l-3.5-3H1.5z"/></g></g><g stroke-width="1.25"><path d="M10 6a2.8 2.8 0 0 1 0 4"/><path d="M12 4a5.6 5.6 0 0 1 0 8"/></g></svg>"##
        }
        Mark::Voice => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="#000"/><g stroke="#000" stroke-width="1.25"></g></mask></defs><g mask="url(#h)"><g fill="currentColor" stroke-width="1"><rect x="5" y="1.5" width="5" height="8" rx="2.5"/></g></g><g stroke-width="1.25"><path d="M3 7.5a4.5 4.5 0 0 0 9 0"/><path d="M7.5 12v2.5"/></g></svg>"##
        }
        Mark::WindowActions => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff" stroke="none"/><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M7.5 0v16M7.5 8.5H16"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="1" y="2" width="14" height="12" rx="2"/></g></svg>"##
        }
        Mark::Qol => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff"/><g fill="#000"><path d="M5.1 3.68L2.48 1.06L1.06 2.48L3.68 5.1z"/></g><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"></g><g fill="#000" stroke="#000"><path d="M8 5.1L10.51 6.55L10.51 9.45L8 10.9L5.49 9.45L5.49 6.55Z" stroke-width="2.5" stroke-linejoin="round"/></g></mask></defs><g mask="url(#h)" fill="currentColor"><circle cx="4.6" cy="4.6" r="3.1"/><g fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M4.6 4.6L12.6 12.6"/></g><g fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M12.9 3.1L9.2 6.8"/></g><g fill="none" stroke="currentColor" stroke-width="2.8" stroke-linecap="round" stroke-linejoin="round"><path d="M8.2 7.8L3.6 12.4"/></g></g><g fill="currentColor"><path fill-rule="evenodd" d="M8 5.1L10.51 6.55L10.51 9.45L8 10.9L5.49 9.45L5.49 6.55ZM9.1 8a1.1 1.1 0 1 0 -2.2 0a1.1 1.1 0 1 0 2.2 0z"/></g></svg>"##
        }
        Mark::App => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="currentColor"><rect x="1.5" y="1.5" width="6" height="6" rx="1.5"/><rect x="8.5" y="1.5" width="6" height="6" rx="1.5"/><rect x="1.5" y="8.5" width="6" height="6" rx="1.5"/><rect x="8.5" y="8.5" width="6" height="6" rx="1.5"/></g></svg>"##
        }
        Mark::Link => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="currentColor"><g transform="translate(8 8) scale(0.36) translate(-24 -24)" fill="none" stroke="currentColor" stroke-width="4.6" stroke-linecap="round" stroke-linejoin="round"><path d="M21 27l6-6"/><path d="M25 13.5l3.5-3.5a8 8 0 0 1 11.3 11.3L36.3 24.8"/><path d="M23 34.5L19.5 38a8 8 0 0 1-11.3-11.3l3.5-3.5"/></g></g></svg>"##
        }
        Mark::PluginAction => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="currentColor"><rect x="5.25" y="1" width="1.5" height="4" rx=".75"/><rect x="9.25" y="1" width="1.5" height="4" rx=".75"/><path d="M3 4.5h10v3a5 5 0 0 1-10 0z"/><rect x="7.25" y="11.5" width="1.5" height="4" rx=".75"/></g></svg>"##
        }
        Mark::ClipText => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff"/><g fill="#000"></g><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M5 4.5h6M5 7h6M5 9.5h6M5 12h3.5"/></g><g fill="#000" stroke="#000"></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="2.5" y="1" width="11" height="14" rx="1.5"/></g><g fill="currentColor"></g></svg>"##
        }
        Mark::ClipCode => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff"/><g fill="#000"></g><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M5.5 5.25L2.75 8l2.75 2.75M10.5 5.25L13.25 8l-2.75 2.75M9 4.75l-2 6.5"/></g><g fill="#000" stroke="#000"></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="0.75" y="2.25" width="14.5" height="11.5" rx="2"/></g><g fill="currentColor"></g></svg>"##
        }
        Mark::ClipImage => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff"/><g fill="#000"><circle cx="10" cy="6.25" r="1.1"/></g><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M3.75 11.25L6.75 8L9 10.25L10.25 9L12.25 11"/></g><g fill="#000" stroke="#000"></g></mask></defs><g mask="url(#h)" fill="currentColor"><rect x="1.5" y="1.5" width="13" height="13" rx="2"/></g><g fill="currentColor"></g></svg>"##
        }
        Mark::ClipFile => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><defs><mask id="h" maskUnits="userSpaceOnUse" x="0" y="0" width="16" height="16"><rect width="16" height="16" fill="#fff"/><g fill="#000"></g><g fill="none" stroke="#000" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M9.25 1.25v3.5h3.5"/></g><g fill="#000" stroke="#000"></g></mask></defs><g mask="url(#h)" fill="currentColor"><path d="M3 2a1 1 0 0 1 1-1h5.5L13 4.5V14a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1z"/></g><g fill="currentColor"></g></svg>"##
        }
        Mark::ClipSecret => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path fill-rule="evenodd" d="M8 1 14 3v4c0 3.8-2.4 6.5-6 8-3.6-1.5-6-4.2-6-8V3Zm-.85 7v3h1.7V8a1.8 1.8 0 1 0-1.7 0Z"/></svg>"##
        }
        Mark::ClipColor => {
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="currentColor"><path d="M9.5 3.5 11 2a2.1 2.1 0 0 1 3 3l-1.5 1.5 1 1-1.6 1.6-5-5L8.5 2.5Z"/><path fill-rule="evenodd" d="m7.5 4.5 4 4-5.8 5.8-4.7.7.7-4.7Zm.2 2.1-4.2 4.2 1.7 1.7 4.2-4.2Z"/></svg>"##
        }
    }
}
