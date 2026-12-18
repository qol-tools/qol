pub(crate) struct HitTest {
    title: String,
}

impl HitTest {
    pub(crate) fn pointer_outside(&self) -> bool {
        !qol_gpui::popup_window::pointer_over_window_by_title(&self.title)
    }
}

pub(crate) fn hit_test(window_title: &str) -> Option<HitTest> {
    Some(HitTest {
        title: window_title.to_string(),
    })
}
