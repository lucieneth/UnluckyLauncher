//! Notification history behind the title bar bell.
//!
//! gpui-component toasts cannot be read back once built, so every toast goes through
//! [`notify`], which records it here before showing it.

use std::{collections::VecDeque, rc::Rc, time::SystemTime};

use gpui::*;
use gpui_component::{
    WindowExt,
    button::ButtonVariants,
    notification::{Notification, NotificationType},
};
use crate::component::controls::Button;

const MAX_ENTRIES: usize = 50;

pub const UPDATE_NOTIFICATION: &str = "launcher-update";

/// A button on a notification. A newer notification with the same key replaces the old one.
#[derive(Clone)]
pub struct NotificationAction {
    pub key: &'static str,
    pub label: SharedString,
    pub run: Rc<dyn Fn(&mut Window, &mut App)>,
}

#[derive(Clone)]
pub struct NotificationEntry {
    pub id: u64,
    pub kind: NotificationType,
    pub message: SharedString,
    pub at: SystemTime,
    pub action: Option<NotificationAction>,
}

#[derive(Default)]
pub struct NotificationCenter {
    entries: VecDeque<NotificationEntry>,
    next_id: u64,
    unread: usize,
}

impl Global for NotificationCenter {}

impl NotificationCenter {
    pub fn entries(cx: &App) -> impl Iterator<Item = &NotificationEntry> {
        cx.try_global::<Self>().into_iter().flat_map(|center| center.entries.iter())
    }

    pub fn unread(cx: &App) -> usize {
        cx.try_global::<Self>().map_or(0, |center| center.unread)
    }

    pub fn mark_read(cx: &mut App) {
        if Self::unread(cx) > 0 {
            cx.default_global::<Self>().unread = 0;
        }
    }

    pub fn clear(cx: &mut App) {
        let center = cx.default_global::<Self>();
        center.entries.clear();
        center.unread = 0;
    }

    pub fn remove(id: u64, cx: &mut App) {
        cx.default_global::<Self>().entries.retain(|entry| entry.id != id);
    }

    pub fn remove_key(key: &str, cx: &mut App) {
        let center = cx.default_global::<Self>();
        center.entries.retain(|entry| entry.action.as_ref().is_none_or(|action| action.key != key));
        center.unread = center.unread.min(center.entries.len());
        cx.refresh_windows();
    }

    pub fn record(kind: NotificationType, message: impl Into<SharedString>, cx: &mut App) {
        Self::push(kind, message.into(), None, cx);
    }

    pub fn record_action(kind: NotificationType, message: impl Into<SharedString>, action: NotificationAction, cx: &mut App) {
        Self::remove_key(action.key, cx);
        Self::push(kind, message.into(), Some(action), cx);
    }

    fn push(kind: NotificationType, message: SharedString, action: Option<NotificationAction>, cx: &mut App) {
        let center = cx.default_global::<Self>();
        center.next_id += 1;
        let id = center.next_id;
        center.entries.push_front(NotificationEntry { id, kind, message, at: SystemTime::now(), action });
        center.entries.truncate(MAX_ENTRIES);
        center.unread = (center.unread + 1).min(MAX_ENTRIES);
        cx.refresh_windows();
    }
}

/// Show a toast and keep it in the notification center. Errors stay until dismissed.
pub fn notify(window: &mut Window, kind: NotificationType, message: impl Into<SharedString>, cx: &mut App) {
    let message = message.into();
    NotificationCenter::record(kind, message.clone(), cx);
    let notification: Notification = (kind, message).into();
    let notification = notification.autohide(!matches!(kind, NotificationType::Error));
    window.push_notification(notification, cx);
}

/// Like [`notify`], with a button in the toast and in the notification center. The toast stays until dismissed.
pub fn notify_action(
    window: &mut Window,
    kind: NotificationType,
    message: impl Into<SharedString>,
    action: NotificationAction,
    cx: &mut App,
) {
    let message = message.into();
    NotificationCenter::record_action(kind, message.clone(), action.clone(), cx);
    let notification: Notification = (kind, message).into();
    let notification = notification.action(move |_, _, cx| {
        let run = action.run.clone();
        Button::new("notification-action").primary().label(action.label.clone()).on_click(cx.listener(move |toast, _, window, cx| {
            toast.dismiss(window, cx);
            let run = run.clone();
            window.defer(cx, move |window, cx| run(window, cx));
        })).into_inner()
    });
    window.push_notification(notification, cx);
}

pub fn ago(at: SystemTime) -> SharedString {
    let secs = SystemTime::now().duration_since(at).map_or(0, |d| d.as_secs());
    match secs {
        0..60 => t::notifications::just_now().into(),
        60..3600 => t::notifications::minutes_ago(secs / 60).into(),
        3600..86400 => t::notifications::hours_ago(secs / 3600).into(),
        _ => t::notifications::days_ago(secs / 86400).into(),
    }
}
