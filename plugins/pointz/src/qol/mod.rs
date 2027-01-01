pub(crate) mod pages;

use qol_plugin_daemon::notification::send_failure;
use qol_runtime::could_not;

use crate::PLUGIN_ID;

pub fn open_settings() {
    if let Err(error) = qol_apps::desktop_integration::open_plugin_settings_via_tray(PLUGIN_ID) {
        send_failure(&could_not("open the settings").logged(error));
    }
}
