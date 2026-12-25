use qol_platform::PressedButton;

pub(crate) struct HitTest {
    title: String,
}

impl HitTest {
    pub(crate) fn pointer_outside(&self, pressed: Option<PressedButton>) -> bool {
        !qol_gpui::popup_window::pointer_over_window_by_title(&self.title, pressed)
    }
}

pub(crate) fn hit_test(window_title: &str) -> Option<HitTest> {
    Some(HitTest {
        title: window_title.to_string(),
    })
}
