pub(super) const RESOURCES_DIR: &str = "resources";
const BUNDLE_FILE: &str = "app.asar";
const BUNDLE_DIR: &str = "app";
const CHROMIUM_PAKS: [&str; 2] = ["chrome_100_percent.pak", "resources.pak"];

pub(super) fn is_app_folder(files: &[String], resources: &[String]) -> bool {
    let holds = |names: &[String], wanted: &str| names.iter().any(|name| name == wanted);
    let has_bundle = holds(resources, BUNDLE_FILE) || holds(resources, BUNDLE_DIR);
    let has_pak = CHROMIUM_PAKS.iter().any(|pak| holds(files, pak));
    has_bundle && has_pak
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn a_folder_with_a_bundle_and_a_chromium_pak_is_an_app_folder() {
        let cases = [
            (
                vec!["Discord", "chrome_100_percent.pak", "resources"],
                vec!["app.asar"],
            ),
            (vec!["code", "resources.pak", "resources"], vec!["app"]),
            (
                vec!["slack", "chrome_100_percent.pak", "resources.pak"],
                vec!["app.asar", "app-update.yml"],
            ),
        ];
        for (files, resources) in cases {
            assert!(
                is_app_folder(&names(&files), &names(&resources)),
                "files: {files:?} resources: {resources:?}"
            );
        }
    }

    #[test]
    fn a_folder_missing_the_bundle_or_the_pak_is_not_an_app_folder() {
        let cases = [
            (
                vec!["chrome", "chrome_100_percent.pak", "resources.pak"],
                vec![],
            ),
            (vec!["app", "resources"], vec!["app.asar"]),
            (vec!["tool", "chrome_200_percent.pak"], vec!["app.asar"]),
            (
                vec!["tool", "resources.pak"],
                vec!["bootstrap", "build_info.json"],
            ),
            (vec![], vec![]),
        ];
        for (files, resources) in cases {
            assert!(
                !is_app_folder(&names(&files), &names(&resources)),
                "files: {files:?} resources: {resources:?}"
            );
        }
    }

    #[test]
    fn a_name_is_matched_whole_and_never_by_its_app_name() {
        let files = names(&["Discord", "discord.pak", "resources.pak.bak"]);
        let resources = names(&["app.asar.bak", "application"]);

        assert!(!is_app_folder(&files, &resources));
    }
}
