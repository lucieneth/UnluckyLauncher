use std::time::Instant;
use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Input, Switch};
use crate::component::motion;
use std::sync::{Arc, atomic::{AtomicIsize, Ordering}};

use bridge::{account::Account, handle::BackendHandle, message::MessageToBackend};
use gpui::{prelude::FluentBuilder, *};
use gpui_component::{
    ActiveTheme, Disableable, Sizable, WindowExt, scroll::ScrollableElement, button::ButtonVariants, h_flex, input::InputState, v_flex,
};
use rand::Rng;
use uuid::Uuid;

use crate::{component::shrinking_text::ShrinkingText, entity::{DataEntities, account::{AccountEntries, AccountExt}}, icon::UnluckyIcon, interface_config::InterfaceConfig, png_render_cache};

const ACCOUNT_HEIGHT: f32 = 60.0;
const ACTION_HEIGHT: f32 = 36.0;
pub const PANEL_WIDTH: f32 = 264.0;
pub const PANEL_PADDING: f32 = 10.0;
const ACCOUNT_GAP: f32 = 8.0;
const ACCOUNT_STRIDE: f32 = ACCOUNT_HEIGHT + ACCOUNT_GAP;

pub fn panel_height(count: usize, window: &Window) -> Pixels {
    let height = 2. * (PANEL_PADDING + 1.) + ACTION_HEIGHT + ACCOUNT_STRIDE * count as f32;
    px(height.min(458.)).min(window.viewport_size().height - px(28.))
}

struct AccountDragInfo {
    // The pinned row is absent from the draggable list. Keep the original indices for the backend.
    indices: Arc<[usize]>,
    index: usize,
    name: SharedString,
    start_y: f32,
    delta: AtomicIsize,
    backend_handle: BackendHandle,
}

impl Drop for AccountDragInfo {
    fn drop(&mut self) {
        let delta = self.delta.load(Ordering::Relaxed);
        if delta != 0 {
            self.backend_handle.send(MessageToBackend::ReorderAccounts {
                from_index: self.indices[self.index],
                delta: self.indices[(self.index as isize + delta) as usize] as isize - self.indices[self.index] as isize,
            });
        }
    }
}

struct AnimateMove {
    from: usize,
    to: usize,
}

struct AccountDragPreview {
    name: SharedString,
}

impl Render for AccountDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = size(px(180.0), px(44.0));

        div()
            .left(px(24.0))
            .top(-size.height.half())
            .child(
                h_flex()
                    .w(size.width)
                    .h(size.height)
                    .px_3()
                    .gap_2()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().popover)
                    .text_color(cx.theme().popover_foreground)
                    .shadow_lg()
                    .child(UnluckyIcon::GripVertical)
                    .child(ShrinkingText::new(self.name.clone())),
            )
    }
}

struct AccountSwap {
    previous: Option<Uuid>,
    target: Uuid,
    distance: Pixels,
    started: Option<Instant>,
}

pub struct Accounts {
    scroll: ScrollHandle,
    swap: Option<AccountSwap>,
    offline: bool,
    backend_handle: BackendHandle,
    accounts: Entity<AccountEntries>,
    animate_move: Option<AnimateMove>,
    drag_clock: motion::DragClock,
    shift_amounts: Vec<f32>,
    last_accounts: Arc<[Account]>
}

impl EventEmitter<DismissEvent> for Accounts {}

pub fn new_accounts_view(data: &DataEntities, cx: &mut App) -> Entity<Accounts> {
    cx.new(|cx| {
        cx.observe(&data.accounts, |_, _, cx| cx.notify()).detach();
        Accounts {
            scroll: ScrollHandle::new(),
            swap: None,
            offline: false,
            backend_handle: data.backend_handle.clone(),
            accounts: data.accounts.clone(),
            animate_move: None,
            drag_clock: Default::default(),
            shift_amounts: Vec::new(),
            last_accounts: Arc::new([]),
        }
    })
}

impl Render for Accounts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hide_skins = InterfaceConfig::get(cx).hide_skins;

        let (accounts, selected_account) = {
            let accounts = self.accounts.read(cx);
            (accounts.accounts.clone(), accounts.selected_account_uuid)
        };

        // Start only once the backend has committed both the selection and the order.
        let mut motion = None;
        if let Some(swap) = &mut self.swap {
            if selected_account == Some(swap.target) {
                let t = motion::progress(*swap.started.get_or_insert_with(Instant::now), motion::SWAP, cx.reduce_motion());
                if t >= 1. || swap.previous.is_none() {
                    self.swap = None;
                    cx.emit(DismissEvent);
                } else {
                    let eased = motion::smooth(t);
                    motion = Some((swap.previous, swap.distance, eased));
                    window.request_animation_frame();
                }
            } else if selected_account != swap.previous || !accounts.iter().any(|a| a.uuid == swap.target) {
                self.swap = None;
            }
        }

        let start_y = window.mouse_position().y.as_f32();

        if let Some(animate_move) = &self.animate_move {
            let reset = if animate_move.from != animate_move.to {
                !Arc::ptr_eq(&accounts, &self.last_accounts)
            } else {
                !cx.has_active_drag()
            };
            if reset {
                self.drag_clock = Default::default();
                self.shift_amounts.clear();
                self.animate_move = None;
            }
        }
        self.last_accounts = accounts.clone();

        let pinned = accounts.iter().position(|account| Some(account.uuid) == selected_account);
        let indices: Arc<[usize]> = (0..accounts.len()).filter(|&i| Some(i) != pinned).collect();
        let step = if self.animate_move.is_some() { self.drag_clock.step(cx.reduce_motion()) } else { 1. };
        let mut selected_row = None;
        let mut moving_rows = Vec::new();
        let items = indices.iter().copied().chain(pinned).enumerate().filter_map(|(account_index, original)| {
            let account = &accounts[original];
            let head = if hide_skins {
                gpui::img(ImageSource::Resource(Resource::Embedded("images/hidden_head.png".into())))
            } else if let Some(head) = &account.head {
                let resize = png_render_cache::ImageTransformation::Resize { width: 32, height: 32 };
                png_render_cache::render_with_transform(head.clone(), resize, cx)
            } else {
                gpui::img(ImageSource::Resource(Resource::Embedded("images/default_head.png".into())))
            };
            let account_name = account.username(InterfaceConfig::get(cx).hide_usernames);

            let selected = Some(account.uuid) == selected_account;
            let group_name: SharedString = format!("account-row-{account_index}").into();
            let uuid = account.uuid;
            let drag_info = AccountDragInfo {
                indices: indices.clone(),
                index: account_index,
                name: account_name.clone(),
                start_y,
                backend_handle: self.backend_handle.clone(),
                delta: AtomicIsize::new(0),
            };

            let row_bg = if selected {
                cx.theme().primary.opacity(0.18)
            } else {
                cx.theme().input_background()
            };
            let row_border = if selected {
                cx.theme().primary
            } else {
                cx.theme().border.opacity(0.55)
            };
            let hover_bg = if selected {
                cx.theme().primary.opacity(0.28)
            } else {
                cx.theme().secondary_hover
            };

            let mut shift = false;
            let mut shift_offset = 0.0;
            if !selected && let Some(animate_move) = &self.animate_move {
                if animate_move.from == account_index {
                    return None;
                }
                shift = if account_index > animate_move.from {
                    shift_offset = ACCOUNT_STRIDE;
                    account_index > animate_move.to
                } else {
                    account_index >= animate_move.to
                };
            }
            let previous_shift_amount = self.shift_amounts.get(account_index).copied().unwrap_or(0.0);
            let desired_shift_amount = if shift {
                ACCOUNT_STRIDE - shift_offset
            } else {
                0.0 - shift_offset
            };
            let shift_amount_delta = previous_shift_amount - desired_shift_amount;
            let new_shift_amount = if shift_amount_delta.abs() < 1.0 {
                desired_shift_amount
            } else {
                previous_shift_amount - shift_amount_delta * step
            };

            if new_shift_amount != desired_shift_amount {
                window.request_animation_frame();
            }
            if previous_shift_amount != new_shift_amount {
                if self.shift_amounts.len() < account_index+1 {
                    self.shift_amounts.resize(account_index+1, 0.0);
                }
                self.shift_amounts[account_index] = new_shift_amount;
            }

            let row = h_flex()
                .id(("account-row", original))
                .flex_none()
                .cursor_pointer()
                .group(group_name.clone())
                .w_full()
                .h(px(ACCOUNT_HEIGHT))
                .top(px(new_shift_amount + shift_offset))
                .px_2()
                .gap_2()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(row_border)
                .bg(row_bg)
                .text_size(rems(0.9375))
                .line_height(rems(1.0))
                .hover(|style| style.bg(hover_bg))
                .on_press(cx.listener(move |this, _, _, cx| {
                    if this.swap.is_some() {
                        return;
                    }
                    if selected {
                        cx.emit(DismissEvent);
                    } else {
                        let top = px(account_index as f32 * ACCOUNT_STRIDE) + this.scroll.offset().y;
                        this.swap = Some(AccountSwap {
                            previous: selected_account,
                            target: uuid,
                            distance: this.scroll.bounds().size.height + px(ACCOUNT_GAP) - top,
                            started: None,
                        });
                        cx.notify();
                        this.backend_handle.send(MessageToBackend::SelectAccount { uuid });
                    }
                }))
                .when(!selected, |this| this.child(
                    div()
                        .id(("account-drag", account_index))
                        .flex()
                        .items_center()
                        .justify_center()
                        .size_6()
                        .min_w_6()
                        .text_color(cx.theme().muted_foreground)
                        .hover(|style| style.text_color(cx.theme().foreground))
                        .child(UnluckyIcon::GripVertical)
                        .cursor_grab()
                        .on_drag(drag_info, move |info: &AccountDragInfo, _, _, cx| {
                            cx.new(|_| AccountDragPreview {
                                name: info.name.clone(),
                            })
                        }),
                ))
                .child(head.size_8().min_w_8().min_h_8().rounded(cx.theme().radius))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_color(if selected { cx.theme().primary } else { cx.theme().foreground })
                        .child(ShrinkingText::new(account_name.clone())),
                )
                .when(selected, |this| this.child(UnluckyIcon::Check))
                .child(
                    Button::new(("account-delete", original))
                        .invisible()
                        .group_hover(group_name.clone(), |style| style.visible())
                        .ghost()
                        .compact()
                        .icon(UnluckyIcon::Trash2)
                        .h_8()
                        .w_8()
                        .danger()
                        .on_click({
                            let backend_handle = self.backend_handle.clone();
                            move |_, _, cx| {
                                cx.stop_propagation();
                                backend_handle.send(MessageToBackend::DeleteAccount { uuid });
                            }
                        })
                ).into_any_element();
            // Lift the swapping rows outside the scroll clip. Placeholders preserve the list layout.
            let row = if let Some((previous, distance, progress)) = motion
                && (selected || Some(uuid) == previous)
            {
                let offset = if selected { 1. - progress } else { progress };
                let arc = 4. * progress * (1. - progress);
                moving_rows.push(div().absolute().w_full().h(px(ACCOUNT_HEIGHT))
                    .bottom(distance * offset)
                    .left(px(if selected { 6. } else { -6. }) * arc)
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().popover)
                    .opacity(if selected { 1. } else { 1. - 0.55 * arc })
                    .child(row));
                div().flex_none().h(px(ACCOUNT_HEIGHT)).into_any_element()
            } else {
                row
            };
            if selected {
                selected_row = Some(row);
                None
            } else {
                Some(row)
            }
        }).collect::<Vec<_>>();

        let owns_minecraft = self.accounts.read(cx).owns_minecraft;
        let offline = self.offline && owns_minecraft;
        let actions = h_flex().w_full().flex_none().gap_2().h(px(ACTION_HEIGHT))
            .child(Button::new("add-account").small().flex_1().h_full().primary()
                .icon(UnluckyIcon::Plus).label(t::account::add::label())
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.offline && this.accounts.read(cx).owns_minecraft {
                        open_offline_dialog(&this.backend_handle, window, cx);
                    } else {
                        crate::root::start_new_account_login(&this.backend_handle, window, cx);
                    }
                })))
            .child(h_flex().gap_1p5().text_sm()
                .child(t::account::add::offline_mode())
                .child(Switch::new("offline-mode").small().checked(offline).disabled(!owns_minecraft)
                    .when(!owns_minecraft, |this| this.tooltip(t::account::add::offline_locked()))
                    .on_click(cx.listener(|this, value, _, cx| {
                        this.offline = *value;
                        cx.notify();
                    }))));

        v_flex()
            .relative()
            .size_full()
            .gap(px(ACCOUNT_GAP))
            .child(actions)
            .when(!indices.is_empty(), |this| this.child(div().relative().flex_1().min_h_0()
                .child(v_flex().id("other-accounts").size_full().gap(px(ACCOUNT_GAP))
                    .overflow_y_scroll().track_scroll(&self.scroll).children(items))
                .vertical_scrollbar(&self.scroll)))
            .children(selected_row)
            .children(moving_rows)
            .when(self.swap.is_some(), |this| this.child(div().absolute().inset_0().occlude()))
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<AccountDragInfo>, window, cx| {
                if cx.active_drag_cursor_style() != Some(CursorStyle::ClosedHand) {
                    cx.set_active_drag_cursor_style(CursorStyle::ClosedHand, window);
                }

                let drag = event.drag(cx);
                let max_delta = drag.indices.len().saturating_sub(1) as isize;
                let from_index = drag.index as isize;

                let delta = event.event.position.y.as_f32() - drag.start_y;
                let relative_delta = delta / ACCOUNT_STRIDE;
                let item_delta = relative_delta.round() as isize;
                let item_delta = item_delta.clamp(-from_index, max_delta - from_index);

                drag.delta.store(item_delta, Ordering::Relaxed);

                let to = (from_index + item_delta) as usize;

                if let Some(animate_move) = &this.animate_move {
                    if animate_move.to == to {
                        return;
                    }
                }

                this.animate_move = Some(AnimateMove { from: from_index as usize, to });
                cx.notify();
            }))
    }
}

fn open_offline_dialog(backend_handle: &BackendHandle, window: &mut Window, cx: &mut App) {
    let name_input = cx.new(|cx| {
        InputState::new(window, cx)
    });
    let uuid_input = cx.new(|cx| {
        InputState::new(window, cx).placeholder(t::account::uuid_random())
    });
    let backend_handle = backend_handle.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let username = name_input.read(cx).value();
        let valid_name = username.len() >= 1 && username.len() <= 16 &&
            username.as_bytes().iter().all(|c| *c > 32 && *c < 127);
        let uuid = uuid_input.read(cx).value();
        let valid_uuid = uuid.is_empty() || Uuid::try_parse(&uuid).is_ok();

        let valid = valid_name && valid_uuid;

        let backend_handle = backend_handle.clone();
        let mut add_button = Button::new("add").label(t::account::add::submit()).disabled(!valid).on_click(move |_, window, cx| {
            window.close_all_dialogs(cx);

            let uuid = if let Ok(uuid) = Uuid::try_parse(&uuid) {
               uuid
            } else {
                let uuid: u128 = rand::thread_rng().r#gen();
                let uuid = (uuid & !0xF0000000000000000000) | 0x30000000000000000000; // set version to 3
                Uuid::from_u128(uuid)
            };

            backend_handle.send(MessageToBackend::AddOfflineAccount {
                name: username.clone().into(),
                uuid
            });
        });

        if valid {
            add_button = add_button.primary();
        }

        dialog.title(t::account::add::offline())
            .child(v_flex()
                .gap_2()
                .child(crate::labelled(t::account::name(), Input::new(&name_input)))
                .child(crate::labelled(t::account::uuid(), Input::new(&uuid_input)))
                .child(add_button)
            )
    });
}
