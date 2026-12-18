include!(concat!(env!("OUT_DIR"), "/plugins.rs"));

pub fn icon(id: &str) -> Option<&'static str> {
    ICONS
        .iter()
        .find_map(|&(plugin, icon)| (plugin == id).then_some(icon))
}
