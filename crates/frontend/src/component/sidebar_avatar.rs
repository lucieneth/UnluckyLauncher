use std::sync::Arc;

use bridge::message::{AccountCapesResult, AccountSkinResult, MessageToBackend};
use gpui::{prelude::*, *};
use gpui_component::v_flex;
use schema::{minecraft_profile::{SkinState, SkinVariant}, unique_bytes::UniqueBytes};
use uuid::Uuid;

use super::{player_model::{PlayerModel, PlayerModelState}, skin_sprite};
use crate::{
    data_asset_loader::DataAssetLoader,
    entity::{DataEntities, account::AppearanceChanged},
    pages::skins_page::DEFAULT_SKIN,
    skin_renderer::HeadLook,
};

/// How far the pointer seems to be in front of the figure. Closer makes the head turn faster.
const LOOK_DISTANCE: f64 = 260.;
/// A neck does not go further than this.
const MAX_HEAD_YAW: f64 = 65.;
const MAX_HEAD_PITCH: f64 = 28.;
/// Smaller changes are invisible at this size and not worth a redraw.
const LOOK_STEP: f64 = 1.5;

/// Turn only the head toward the pointer, given its offset from the face.
fn look_at(offset: Point<Pixels>, body_yaw: f64, body_pitch: f64) -> HeadLook {
    let (x, y) = (offset.x.to_f64(), offset.y.to_f64());
    let yaw = x.atan2(LOOK_DISTANCE).to_degrees() - body_yaw;
    let yaw = (yaw + 180.).rem_euclid(360.) - 180.;
    let pitch = y.atan2(x.hypot(LOOK_DISTANCE)).to_degrees() - body_pitch;
    let settle = |angle: f64, limit: f64| ((angle / LOOK_STEP).round() * LOOK_STEP).clamp(-limit, limit);
    HeadLook { yaw: settle(yaw, MAX_HEAD_YAW), pitch: settle(pitch, MAX_HEAD_PITCH) }
}

struct Sprite {
    skin: UniqueBytes,
    scale: u32,
    image: Arc<RenderImage>,
}

pub(crate) struct SidebarAvatar {
    data: DataEntities,
    account: Option<Uuid>,
    model: Entity<PlayerModelState>,
    request: Option<Task<()>>,
    cape: Option<Resource>,
    drag: Option<Point<Pixels>>,
    sprite: Option<Sprite>,
    skin_pending: bool,
}

impl SidebarAvatar {
    pub fn new(data: DataEntities, cx: &mut Context<Self>) -> Self {
        cx.observe(&data.accounts, |this, _, cx| {
            this.sync_account(cx);
            cx.notify();
        })
        .detach();
        cx.subscribe(&data.accounts, |this, _, event: &AppearanceChanged, cx| {
            if this.account == Some(event.0) {
                this.load(Some(event.0), cx);
            }
        })
        .detach();
        let mut this = Self {
            data,
            account: None,
            model: PlayerModelState::new(cx, DEFAULT_SKIN.clone(), SkinVariant::Classic),
            request: None,
            cape: None,
            drag: None,
            sprite: None,
            skin_pending: false,
        };
        this.sync_account(cx);
        this
    }

    fn sync_account(&mut self, cx: &mut Context<Self>) {
        let account = self.data.accounts.read(cx).selected_account.as_ref()
            .filter(|account| !account.offline)
            .map(|account| account.uuid);
        if account != self.account {
            self.load(account, cx);
        }
    }

    /// The flat figure for the account button. `None` until the account's skin is known.
    pub fn sprite(&mut self, scale: u32, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        if self.skin_pending {
            return None;
        }
        let skin = self.model.read(cx).skin.clone();
        if let Some(sprite) = &self.sprite
            && sprite.scale == scale
            && sprite.skin == skin
        {
            return Some(sprite.image.clone());
        }
        let image = skin_sprite::render(&skin, scale).or_else(|| skin_sprite::render(&DEFAULT_SKIN, scale))?;
        if let Some(old) = self.sprite.replace(Sprite { skin, scale, image: image.clone() }) {
            cx.drop_image(old.image, None);
        }
        Some(image)
    }

    fn load(&mut self, account: Option<Uuid>, cx: &mut Context<Self>) {
        // Dropping the previous task prevents a late response from replacing a newer profile.
        self.request = None;
        if self.account != account {
            self.account = account;
            self.model = PlayerModelState::new(cx, DEFAULT_SKIN.clone(), SkinVariant::Classic);
            self.cape = None;
            self.drag = None;
            self.skin_pending = account.is_some();
        }
        let Some(account) = account else { return };
        let (result, skin) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetAccountSkin { account, result });
        let (result, capes) = tokio::sync::oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::GetAccountCapes { account, result });
        self.request = Some(cx.spawn(async move |this, cx| {
            let skin = skin.await;
            _ = this.update(cx, |this, cx| {
                this.skin_pending = false;
                if let Ok(AccountSkinResult::Success { skin, variant }) = skin {
                    this.model.update(cx, |model, _| {
                        model.skin = skin.unwrap_or_else(|| DEFAULT_SKIN.clone());
                        model.variant = variant;
                    });
                }
                cx.notify();
            });
            if let Ok(AccountCapesResult::Success { capes }) = capes.await {
                _ = this.update(cx, |this, cx| {
                    this.cape = capes
                        .iter()
                        .find(|cape| cape.state == SkinState::Active)
                        .map(|cape| Resource::Uri(SharedString::new(cape.url.clone()).into()));
                    this.model.as_mut(cx).cape = None;
                    cx.notify();
                });
            }
        }));
    }

    fn pointer_moved(&mut self, position: Point<Pixels>, face: Point<Pixels>, cx: &mut Context<Self>) {
        let turned = self.drag.map(|previous| {
            self.drag = Some(position);
            (position.x - previous.x).to_f64() * 2.5
        });
        let changed = self.model.update(cx, |model, _| {
            // Only dragging turns the body.
            model.yaw = (model.yaw + turned.unwrap_or(0.)) % 360.;
            let head = look_at(position - face, model.yaw, model.pitch);
            std::mem::replace(&mut model.head, head) != head
        });
        if changed || turned.is_some() {
            cx.notify();
        }
    }
}

impl Render for SidebarAvatar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(source) = &self.cape
            && let Some(bytes) = window.use_asset::<DataAssetLoader>(source, cx).flatten()
        {
            self.model.as_mut(cx).cape = Some(bytes);
            self.cape = None;
        }

        let this = cx.weak_entity();
        v_flex()
            .id("sidebar-avatar")
            .relative()
            .size_full()
            .max_h(px(210.))
            .items_center()
            .cursor_grab()
            .child(
                // Listen to the whole window, so the figure watches the pointer everywhere.
                canvas(|_, _, _| {}, move |bounds, _, window, _| {
                    let face = point(bounds.center().x, bounds.top() + bounds.size.height * 0.2);
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            _ = this.update(cx, |this, cx| this.pointer_moved(event.position, face, cx));
                        }
                    });
                })
                .absolute()
                .inset_0(),
            )
            .child(PlayerModel::preview(&self.model))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.drag = Some(event.position);
                }),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use gpui::{point, px};

    use super::{MAX_HEAD_PITCH, MAX_HEAD_YAW, look_at};

    #[test]
    fn head_follows_the_pointer_and_stops_at_the_neck() {
        let ahead = look_at(point(px(0.), px(0.)), 0., 0.);
        assert_eq!((ahead.yaw, ahead.pitch), (0., 0.));
        let right = look_at(point(px(260.), px(0.)), 0., 0.);
        assert_eq!((right.yaw, right.pitch), (45., 0.));
        // The body faces the other way, so the head only goes as far as the shoulder.
        let behind = look_at(point(px(900.), px(-5000.)), 200., 0.);
        assert!(behind.yaw.abs() <= MAX_HEAD_YAW);
        assert_eq!(behind.pitch, -MAX_HEAD_PITCH);
    }
}
