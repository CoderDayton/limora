//! A desktop notification, and the click on it.
use futures_lite::StreamExt;
use notify_rust::Notification;

const OPEN: &str = "default";

pub(crate) struct Notice {
    /// Sends the desktop's activation token, if it gave one with the click.
    pub clicked: async_channel::Receiver<Option<String>>,
    pub opened: async_channel::Sender<()>,
    /// Dropping it closes the popup and ends the wait behind it, which a
    /// desktop that never reports an expired popup closed would leave running.
    pub keep: async_channel::Sender<()>,
}

#[derive(Debug, PartialEq)]
enum Heard {
    Nothing,
    Token(String),
    Click,
    /// Closed, or some other action.
    Over,
}

fn heard(id: u32, message: &zbus::Message) -> Heard {
    let header = message.header();
    let body = message.body();
    let text = || {
        let (of, text) = body.deserialize::<(u32, String)>().ok()?;
        (of == id).then_some(text)
    };
    match header.member().map(|member| member.as_str()) {
        Some("ActivationToken") => text().map_or(Heard::Nothing, Heard::Token),
        Some("ActionInvoked") => match text() {
            Some(action) if action == OPEN => Heard::Click,
            Some(_) => Heard::Over,
            None => Heard::Nothing,
        },
        Some("NotificationClosed") => match body.deserialize::<(u32, u32)>() {
            Ok((of, _)) if of == id => Heard::Over,
            _ => Heard::Nothing,
        },
        _ => Heard::Nothing,
    }
}

async fn signals() -> zbus::Result<zbus::MessageStream> {
    let connection = zbus::Connection::session().await?;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.Notifications")
        .build()?;
    zbus::MessageStream::for_match_rule(rule, &connection, None).await
}

/// Waits until popup `id` is clicked or gone. A click yields the activation
/// token sent just before it, which Wayland needs to raise the window.
async fn wait_for_click(
    id: u32,
    mut signals: impl futures_lite::Stream<Item = zbus::Result<zbus::Message>> + Unpin,
) -> Option<Option<String>> {
    let mut token = None;
    while let Some(Ok(message)) = signals.next().await {
        match heard(id, &message) {
            Heard::Nothing => {}
            Heard::Token(sent) => token = Some(sent),
            Heard::Click => return Some(token),
            Heard::Over => break,
        }
    }
    None
}

pub(crate) fn notify(title: &str, body: &str) -> Notice {
    let (click, clicked) = async_channel::bounded(1);
    let (opened, done) = async_channel::bounded(1);
    let (keep, dropped) = async_channel::bounded::<()>(1);
    let (title, body) = (title.to_owned(), body.to_owned());
    std::thread::spawn(move || {
        // Listening before the popup exists, so no signal of its is missed.
        let Ok(signals) = futures_lite::future::block_on(signals()) else {
            return;
        };
        let Ok(handle) = Notification::new()
            .appname("Limora")
            .icon("limora")
            .summary(&title)
            .body(&body)
            .action(OPEN, "Open")
            .show()
        else {
            return;
        };
        let chosen = futures_lite::future::block_on(futures_lite::future::or(
            wait_for_click(handle.id(), signals),
            async {
                // Nothing is ever sent: this returns when `keep` is dropped.
                let _ = dropped.recv().await;
                handle.close_async().await;
                None
            },
        ));
        if let Some(token) = chosen
            && click.try_send(token).is_ok()
            && done.recv_blocking().is_ok()
        {
            handle.close();
        }
    });
    Notice {
        clicked,
        opened,
        keep,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signal<B>(member: &str, body: &B) -> zbus::Result<zbus::Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        zbus::Message::signal(
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            member,
        )
        .build(body)
    }

    fn click_on(signals: Vec<zbus::Result<zbus::Message>>) -> Option<Option<String>> {
        let signals = futures_lite::stream::iter(signals);
        futures_lite::future::block_on(wait_for_click(7, signals))
    }

    #[test]
    fn only_the_notification_body_counts_as_a_click() {
        let click = signal("ActionInvoked", &(7u32, OPEN));
        assert_eq!(click_on(vec![click]), Some(None));
        let other = signal("ActionInvoked", &(7u32, "other"));
        assert_eq!(click_on(vec![other]), None);
        let closed = signal("NotificationClosed", &(7u32, 1u32));
        assert_eq!(click_on(vec![closed]), None);
    }

    #[test]
    fn a_click_carries_its_own_activation_token() {
        let signals = vec![
            signal("ActivationToken", &(8u32, "theirs")),
            signal("ActionInvoked", &(8u32, OPEN)),
            signal("ActivationToken", &(7u32, "ours")),
            signal("ActionInvoked", &(7u32, OPEN)),
        ];
        assert_eq!(click_on(signals), Some(Some("ours".into())));
    }

    #[test]
    #[ignore = "shows a popup on the desktop"]
    fn dropping_a_notice_ends_its_wait() {
        let notice = notify("Limora test", "This closes by itself");
        let pause = std::time::Duration::from_secs(1);
        std::thread::sleep(pause);
        assert!(!notice.clicked.is_closed(), "no popup to wait on");
        drop(notice.keep);
        std::thread::sleep(pause);
        // The waiting thread holds the other end until it returns.
        assert!(notice.clicked.is_closed(), "the wait is still running");
    }
}
