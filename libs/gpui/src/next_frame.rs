use futures::channel::oneshot;
use gpui::{AnyWindowHandle, AppContext, AsyncApp, AsyncWindowContext};

pub async fn next_frame(cx: &mut AsyncWindowContext) -> bool {
    let (sent, arrived) = oneshot::channel();
    cx.on_next_frame(move |_, _| {
        let _ = sent.send(());
    });
    arrived.await.is_ok()
}

pub async fn next_frame_of(cx: &AsyncApp, window: AnyWindowHandle) -> bool {
    let (sent, arrived) = oneshot::channel();
    let queued = cx.update(|app| {
        app.update_window(window, |_, window, _| {
            window.on_next_frame(move |_, _| {
                let _ = sent.send(());
            });
        })
    });
    matches!(queued, Ok(Ok(()))) && arrived.await.is_ok()
}
