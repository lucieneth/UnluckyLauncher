//! Notification history behind the title bar bell.
//!
//! gpui-component toasts cannot be read back once built, so every toast goes through
//! [`notify`], which records it here before showing it.

use std::{collections::VecDeque, time::SystemTime};

use gpui::*;
use gpui_component::{
    WindowExt,
    notification::{Notification, NotificationType},
};

const MAX_ENTRIES: usize = 50;

#[derive(Clone)]
pub struct NotificationEntry {
    pub id: u64,
    pub kind: NotificationType,
    pub message: SharedString,
    pub at: SystemTime,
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

    pub fn record(kind: NotificationType, message: impl Into<SharedString>, cx: &mut App) {
        let center = cx.default_global::<Self>();
        center.next_id += 1;
        let id = center.next_id;
        center.entries.push_front(NotificationEntry { id, kind, message: message.into(), at: SystemTime::now() });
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

pub fn ago(at: SystemTime) -> SharedString {
    let secs = SystemTime::now().duration_since(at).map_or(0, |d| d.as_secs());
    match secs {
        0..60 => t::notifications::just_now().into(),
        60..3600 => t::notifications::minutes_ago(secs / 60).into(),
        3600..86400 => t::notifications::hours_ago(secs / 3600).into(),
        _ => t::notifications::days_ago(secs / 86400).into(),
    }
}
