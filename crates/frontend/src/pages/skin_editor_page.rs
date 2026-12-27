use std::{cell::Cell, path::PathBuf, rc::Rc};

use bridge::message::{MessageToBackend, UrlOrFile};
use gpui::{prelude::*, *};
use gpui_component::{
    ActiveTheme as _, Disableable, Icon, Sizable, button::ButtonVariants, color_picker::{ColorPicker, ColorPickerEvent, ColorPickerState}, h_flex,
    input::InputState, notification::NotificationType, scroll::ScrollableElement, skeleton::Skeleton, slider::{SliderEvent, SliderState, SliderValue}, v_flex,
};
use image::RgbaImage;
use schema::{minecraft_profile::SkinVariant, unique_bytes::UniqueBytes};
use tokio::sync::oneshot;

use crate::deck::pad::OnPress;
use crate::component::controls::{Button, Input, Slider};
use crate::{
    FrontendDirectories,
    component::{motion::SlidingHighlight, player_model_widget::PlayerModelWidget, section::{button_text, panel, section_header, switch_bar, switch_tab}},
    entity::{DataEntities, account::AppearanceChanged}, icon::UnluckyIcon, notifications::notify,
    pages::{page::Page, skins_page::DEFAULT_SKIN, syncing_page::open_question},
    skin_edit::{Depth, Edit, Filter, Layer, Part, PartArea, Preset, Scope, SkinDraft, built_in_presets, line, read_presets, same_color_around, save_preset, to_png},
    skin_renderer::determine_skin_variant, skin_thumbnail_cache::{SkinThumbnailCache, THUMB_HEIGHT, THUMB_WIDTH}, ui::PageType,
};

/// The most room that an unfolded part takes up
const CANVAS_SIZE: (f32, f32) = (448., 320.);

/// Keeps the edits while another page is open
#[derive(Default)]
struct KeptDraft(Option<SkinDraft>);

impl gpui::Global for KeptDraft {}

/// Opens a skin in the editor, asks first when that would lose edits
pub(crate) fn edit_skin(skin: UniqueBytes, variant: SkinVariant, window: &mut Window, cx: &mut App) {
    let open = move |window: &mut Window, cx: &mut App| {
        let Some(draft) = SkinDraft::open(&skin, variant) else {
            notify(window, NotificationType::Error, t::skin_editor::cannot_open(), cx);
            return;
        };
        cx.set_global(KeptDraft(Some(draft)));
        crate::root::switch_page(PageType::SkinEditor, &[PageType::Skins], window, cx);
    };
    if cx.default_global::<KeptDraft>().0.as_ref().is_some_and(SkinDraft::has_unsaved_changes) {
        ask_to_discard(open, window, cx);
    } else {
        open(window, cx);
    }
}

fn ask_to_discard(on_accept: impl Fn(&mut Window, &mut App) + 'static, window: &mut Window, cx: &mut App) {
    open_question(
        t::skin_editor::discard::title().into(), t::skin_editor::discard::accept().into(), true, || true,
        |_, _| div().text_sm().child(t::skin_editor::discard::text()).into_any_element(),
        on_accept, window, cx,
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Pencil,
    Eraser,
    Fill,
    Pick,
}

impl Tool {
    const ALL: [Self; 4] = [Self::Pencil, Self::Eraser, Self::Fill, Self::Pick];

    fn icon(self) -> UnluckyIcon {
        match self {
            Self::Pencil => UnluckyIcon::Brush,
            Self::Eraser => UnluckyIcon::Eraser,
            Self::Fill => UnluckyIcon::Droplet,
            Self::Pick => UnluckyIcon::Pipette,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Pencil => t::skin_editor::tool::pencil(),
            Self::Eraser => t::skin_editor::tool::eraser(),
            Self::Fill => t::skin_editor::tool::fill(),
            Self::Pick => t::skin_editor::tool::pick(),
        }
    }
}

/// Makes the picked one of several buttons stand out
fn choice(button: Button, is_picked: bool) -> Button {
    if is_picked { button.primary() } else { button.ghost() }
}

fn part_title(part: Part) -> &'static str {
    match part {
        Part::Head => t::skin_editor::part::head(),
        Part::Body => t::skin_editor::part::body(),
        Part::RightArm => t::skin_editor::part::right_arm(),
        Part::LeftArm => t::skin_editor::part::left_arm(),
        Part::RightLeg => t::skin_editor::part::right_leg(),
        Part::LeftLeg => t::skin_editor::part::left_leg(),
    }
}

fn filter_title(filter: Filter) -> &'static str {
    match filter {
        Filter::Greyscale => t::skin_editor::filter::greyscale(),
        Filter::Sepia => t::skin_editor::filter::sepia(),
        Filter::Invert => t::skin_editor::filter::invert(),
        Filter::Lighten => t::skin_editor::filter::lighten(),
        Filter::Darken => t::skin_editor::filter::darken(),
        Filter::Tint(_) => t::skin_editor::filter::tint(),
    }
}

fn preset_title(id: &str) -> &'static str {
    match id {
        "santa_hat" => t::skin_editor::preset::santa_hat(),
        "pumpkin_head" => t::skin_editor::preset::pumpkin_head(),
        "ghost" => t::skin_editor::preset::ghost(),
        _ => t::skin_editor::preset::old_photo(),
    }
}

fn layer_title(layer: &Layer) -> SharedString {
    let kind = match &layer.edit {
        Edit::Paint(_) => t::skin_editor::layer::paint(),
        Edit::Stamp { .. } => t::skin_editor::layer::picture(),
        Edit::Filter { filter, .. } => filter_title(*filter),
    };
    let title = match &layer.name {
        Some(name) if matches!(layer.edit, Edit::Filter { .. }) => format!("{name}: {kind}"),
        Some(name) => name.clone(),
        None => kind.to_owned(),
    };
    match &layer.edit {
        Edit::Filter { scope: Scope::Part(part), .. } => format!("{title} ({})", part_title(*part)).into(),
        _ => title.into(),
    }
}

fn to_hsla([r, g, b]: [u8; 3]) -> Hsla {
    rgb(u32::from_be_bytes([0, r, g, b])).into()
}

fn from_hsla(color: Hsla) -> [u8; 3] {
    let color = Rgba::from(color);
    [color.r, color.g, color.b].map(|channel| (channel * 255.).round() as u8)
}

struct Stroke {
    layer: usize,
    last: (u32, u32),
}

/// Edits a skin in layers. The skin that was opened stays as it is.
pub struct SkinEditorPage {
    data: DataEntities,
    draft: Option<SkinDraft>,
    /// The draft with all its layers
    image: RgbaImage,
    model: Entity<PlayerModelWidget>,
    part: Part,
    depth: Depth,
    tool: Tool,
    color: Entity<ColorPickerState>,
    selected_layer: Option<usize>,
    hovered: Option<(u32, u32)>,
    stroke: Option<Stroke>,
    canvas_bounds: Rc<Cell<Bounds<Pixels>>>,
    only_this_part: bool,
    /// One for every layer, only filters have a slider
    amounts: Vec<Option<(Entity<SliderState>, Subscription)>>,
    built_in: Vec<(&'static str, Preset)>,
    presets: Vec<Preset>,
    preset_folder: PathBuf,
    preset_name: Entity<InputState>,
    depth_highlight: SlidingHighlight,
    scope_highlight: SlidingHighlight,
    thumbnails: Entity<SkinThumbnailCache>,
    is_saving: bool,
    _subscriptions: [Subscription; 2],
}

impl SkinEditorPage {
    pub fn new(data: &DataEntities, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let color = cx.new(|cx| ColorPickerState::new(window, cx).default_value(to_hsla([200, 32, 43])));
        let picked = cx.subscribe(&color, |page, _, _: &ColorPickerEvent, cx| {
            if matches!(page.tool, Tool::Eraser | Tool::Pick) {
                page.tool = Tool::Pencil;
            }
            cx.notify();
        });
        let kept = cx.on_release(|page, cx| cx.set_global(KeptDraft(page.draft.take())));

        let mut page = Self {
            data: data.clone(),
            draft: cx.default_global::<KeptDraft>().0.take(),
            image: RgbaImage::new(64, 64),
            model: cx.new(|cx| PlayerModelWidget::new(cx, DEFAULT_SKIN.clone()).without_variants()),
            part: Part::Head,
            depth: Depth::Inner,
            tool: Tool::Pencil,
            color,
            selected_layer: None,
            hovered: None,
            stroke: None,
            canvas_bounds: Rc::default(),
            only_this_part: false,
            amounts: Vec::new(),
            built_in: built_in_presets(),
            presets: Vec::new(),
            preset_folder: cx.global::<FrontendDirectories>().root_folder.join("skin_presets"),
            preset_name: cx.new(|cx| InputState::new(window, cx).placeholder(t::skin_editor::preset::name())),
            depth_highlight: SlidingHighlight::default(),
            scope_highlight: SlidingHighlight::default(),
            thumbnails: SkinThumbnailCache::new(cx),
            is_saving: false,
            _subscriptions: [picked, kept],
        };
        page.layers_changed(cx);
        page.load_presets(cx);
        page
    }

    fn load_presets(&self, cx: &mut Context<Self>) {
        let folder = self.preset_folder.clone();
        let read = cx.background_spawn(async move { read_presets(&folder) });
        cx.spawn(async move |page, cx| {
            let presets = read.await;
            _ = page.update(cx, |page, cx| {
                page.presets = presets;
                cx.notify();
            });
        }).detach();
    }

    fn open(&mut self, skin: &[u8], variant: SkinVariant, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = SkinDraft::open(skin, variant) else {
            notify(window, NotificationType::Error, t::skin_editor::cannot_open(), cx);
            return;
        };
        self.draft = Some(draft);
        self.selected_layer = None;
        self.layers_changed(cx);
    }

    /// Draws the skin again
    fn redraw(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = &self.draft {
            self.image = draft.flatten();
            let (png, variant) = (to_png(&self.image), draft.variant());
            self.model.update(cx, |model, cx| {
                model.set_skin(cx, png, variant);
                cx.notify();
            });
        }
        cx.notify();
    }

    /// Like `redraw`, for when layers were added, removed or moved
    fn layers_changed(&mut self, cx: &mut Context<Self>) {
        let layers = self.draft.as_ref().map(SkinDraft::layers).unwrap_or_default();
        self.selected_layer = self.selected_layer.filter(|index| *index < layers.len());
        self.amounts = layers.iter().enumerate().map(|(index, layer)| {
            let Edit::Filter { amount, .. } = layer.edit else { return None };
            let slider = cx.new(|_| SliderState::new().min(0.).max(100.).step(1.).default_value(amount * 100.));
            let subscription = cx.subscribe(&slider, move |page, _, event: &SliderEvent, cx| {
                if let SliderEvent::Change(SliderValue::Single(value)) = event && let Some(draft) = &mut page.draft {
                    draft.set_amount(index, value / 100.);
                    page.redraw(cx);
                }
            });
            Some((slider, subscription))
        }).collect();
        self.redraw(cx);
    }

    fn change(&mut self, change: impl FnOnce(&mut SkinDraft), cx: &mut Context<Self>) {
        self.stroke = None;
        if let Some(draft) = &mut self.draft {
            change(draft);
            self.layers_changed(cx);
        }
    }

    fn area(&self) -> PartArea {
        PartArea::new(self.part, self.depth, self.draft.as_ref().is_some_and(SkinDraft::is_slim))
    }

    fn current_color(&self, cx: &App) -> [u8; 3] {
        self.color.read(cx).value().map(from_hsla).unwrap_or_default()
    }

    /// How big a pixel of the skin is drawn
    fn zoom(&self) -> f32 {
        let bounds = self.area().bounds();
        (CANVAS_SIZE.0 / bounds.width as f32).min(CANVAS_SIZE.1 / bounds.height as f32).floor()
    }

    fn pixel_at(&self, position: Point<Pixels>) -> Option<(u32, u32)> {
        let canvas = self.canvas_bounds.get();
        if !canvas.contains(&position) {
            return None;
        }
        let area = self.area();
        let at = |offset: Pixels| (offset.as_f32() / self.zoom()).floor() as u32;
        let (x, y) = (area.bounds().x + at(position.x - canvas.origin.x), area.bounds().y + at(position.y - canvas.origin.y));
        area.side_at(x, y).map(|_| (x, y))
    }

    fn press(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((x, y)) = self.pixel_at(position) else { return };
        let color = self.current_color(cx);
        let Some((_, side)) = self.area().side_at(x, y) else { return };
        match self.tool {
            Tool::Pick => {
                let picked = self.image.get_pixel(x, y).0;
                if picked[3] > 0 {
                    self.color.update(cx, |state, cx| state.set_value(to_hsla([picked[0], picked[1], picked[2]]), window, cx));
                    self.tool = Tool::Pencil;
                    cx.notify();
                }
            },
            Tool::Fill => {
                let pixels = same_color_around(&self.image, side, x, y);
                let preferred = self.selected_layer;
                let mut layer = 0;
                self.change(|draft| {
                    layer = draft.start_painting(preferred);
                    draft.paint(layer, pixels, color);
                }, cx);
                self.selected_layer = Some(layer);
            },
            Tool::Pencil | Tool::Eraser => {
                let Some(draft) = &mut self.draft else { return };
                let layer = draft.start_painting(self.selected_layer);
                self.stroke = Some(Stroke { layer, last: (x, y) });
                self.selected_layer = Some(layer);
                self.draw_to((x, y), cx);
                self.layers_changed(cx);
            },
        }
    }

    fn draw_to(&mut self, to: (u32, u32), cx: &mut Context<Self>) {
        let (area, color) = (self.area(), self.current_color(cx));
        let (Some(draft), Some(stroke)) = (&mut self.draft, &mut self.stroke) else { return };
        // The mouse can pass one of the corners that belong to no side
        let pixels = line(stroke.last, to).into_iter().filter(|(x, y)| area.side_at(*x, *y).is_some());
        if self.tool == Tool::Eraser {
            draft.erase(stroke.layer, pixels);
        } else {
            draft.paint(stroke.layer, pixels, color);
        }
        stroke.last = to;
    }

    fn drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let pixel = self.pixel_at(event.position);
        if pixel == self.hovered {
            return;
        }
        self.hovered = pixel;
        if event.pressed_button != Some(MouseButton::Left) {
            self.stroke = None;
        }
        if self.stroke.is_some() && let Some(pixel) = pixel {
            self.draw_to(pixel, cx);
            self.redraw(cx);
        }
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        self.is_saving = true;
        // What is painted while it saves isn't in the file
        let mut saved_draft = draft.clone();
        let (sender, receiver) = oneshot::channel();
        self.data.backend_handle.send(MessageToBackend::AddToSkinLibrary {
            source: UrlOrFile::Bytes { bytes: to_png(&draft.flatten()), filename: "edited skin.png".into(), saved: sender },
        });
        cx.spawn_in(window, async move |page, cx| {
            let saved = receiver.await.is_ok();
            _ = page.update_in(cx, |page, window, cx| {
                page.is_saving = false;
                if saved {
                    saved_draft.mark_saved();
                    if let Some(draft) = &mut page.draft {
                        draft.take_saved_from(&saved_draft);
                    }
                    notify(window, NotificationType::Success, t::skin_editor::saved(), cx);
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn save_as_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.preset_name.read(cx).value().trim().to_owned();
        let Some(draft) = &self.draft else { return };
        if name.is_empty() || draft.layers().is_empty() {
            return;
        }
        // The names of other presets would only be confusing in this one
        let layers = draft.layers().iter().filter(|layer| !layer.hidden).cloned().map(|layer| Layer { name: None, ..layer }).collect();
        let (folder, preset) = (self.preset_folder.clone(), Preset { name, layers });
        let write = cx.background_spawn(async move { save_preset(&folder, &preset) });
        cx.spawn_in(window, async move |page, cx| {
            let result = write.await;
            _ = page.update_in(cx, |page, window, cx| match result {
                Ok(_) => {
                    page.preset_name.update(cx, |input, cx| input.set_value("", window, cx));
                    page.load_presets(cx);
                    notify(window, NotificationType::Success, t::skin_editor::preset::saved(), cx);
                },
                Err(error) => {
                    log::error!("Can't save skin preset: {error}");
                    notify(window, NotificationType::Error, t::skin_editor::preset::not_saved(&error.to_string()), cx);
                },
            });
        }).detach();
    }

    fn render_start(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let skins = self.data.use_skin_library(cx).map(|library| library.skins.clone());
        let is_loading = skins.is_none();
        let skins = std::iter::once(DEFAULT_SKIN.clone()).chain(skins.iter().flat_map(|skins| skins.iter().cloned())).collect::<Vec<_>>();
        let (width, height) = (px(THUMB_WIDTH as f32), px(THUMB_HEIGHT as f32));
        let cards = skins.into_iter().enumerate().map(|(index, skin)| {
            let variant = determine_skin_variant(&skin).unwrap_or(SkinVariant::Classic);
            let thumbnail = self.thumbnails.update(cx, |cache, cx| cache.get_or_queue(&skin, variant, cx));
            let theme = cx.theme();
            let hover = theme.secondary_hover;
            h_flex().id(("open-skin", index)).size(px(144.)).justify_center().cursor_pointer()
                .rounded(theme.radius_lg).bg(theme.secondary).border_1().border_color(theme.border)
                .hover(move |this| this.bg(hover))
                .child(match thumbnail {
                    Some(thumbnail) => img(thumbnail).w(width).h(height).into_any_element(),
                    None => Skeleton::new().w(width).h(height).into_any_element(),
                })
                .on_press(cx.listener(move |page, _, window, cx| page.open(&skin, variant, window, cx)))
        }).collect::<Vec<_>>();

        v_flex().id("skin-editor-start").size_full().overflow_y_scrollbar().px_8().pt_4().pb_8().gap_6()
            .child(section_header(UnluckyIcon::Shirt, t::skin_editor::choose(), None, cx.theme()))
            .child(h_flex().w_full().gap_3().flex_wrap().children(cards)
                .when(is_loading, |this| this.child(Skeleton::new().size(px(144.)))))
            .into_any_element()
    }

    fn render_toolbar(&self, draft: &SkinDraft, cx: &mut Context<Self>) -> Div {
        let account = {
            let accounts = self.data.accounts.read(cx);
            accounts.selected_account.as_ref().filter(|account| !account.offline).map(|account| account.uuid)
        };
        h_flex().w_full().gap_2().flex_wrap()
            .child(Button::new("other").ghost().icon(UnluckyIcon::ArrowLeft).child(button_text(t::skin_editor::other_skin()))
                .on_click(cx.listener(|page, _, window, cx| {
                    let entity = cx.entity();
                    let close = move |_: &mut Window, cx: &mut App| entity.update(cx, |page, cx| {
                        page.draft = None;
                        page.layers_changed(cx);
                    });
                    if page.draft.as_ref().is_some_and(SkinDraft::has_unsaved_changes) {
                        ask_to_discard(close, window, cx);
                    } else {
                        page.draft = None;
                        page.layers_changed(cx);
                    }
                })))
            .child(div().flex_1())
            .child(Button::new("undo").ghost().icon(UnluckyIcon::Undo).tooltip(t::skin_editor::undo()).disabled(!draft.can_undo())
                .on_click(cx.listener(|page, _, _, cx| page.change(SkinDraft::undo, cx))))
            .child(Button::new("redo").ghost().icon(UnluckyIcon::Redo).tooltip(t::skin_editor::redo()).disabled(!draft.can_redo())
                .on_click(cx.listener(|page, _, _, cx| page.change(SkinDraft::redo, cx))))
            .child(Button::new("save").icon(UnluckyIcon::Plus).child(button_text(t::skin_editor::save())).disabled(self.is_saving)
                .on_click(cx.listener(|page, _, window, cx| page.save(window, cx))))
            .child(Button::new("apply").primary().icon(UnluckyIcon::Shirt).child(button_text(t::skin_editor::apply())).disabled(account.is_none())
                .when(account.is_none(), |this| this.tooltip(t::skin_editor::needs_account()))
                .on_click(cx.listener(move |page, _, window, cx| {
                    let (Some(account), Some(draft)) = (account, &page.draft) else { return };
                    page.data.backend_handle.send(MessageToBackend::SetAccountSkin {
                        account, skin: to_png(&draft.flatten()), variant: draft.variant(),
                    });
                    page.data.accounts.update(cx, |_, cx| cx.emit(AppearanceChanged(account)));
                    notify(window, NotificationType::Info, t::skin_editor::applying(), cx);
                })))
    }

    fn render_canvas(&self, cx: &mut Context<Self>) -> AnyElement {
        let (area, zoom, theme) = (self.area(), self.zoom(), cx.theme());
        let whole = area.bounds();
        let (light, dark) = (theme.muted, theme.border);
        let (outline_color, hover_color) = (theme.muted_foreground.opacity(0.6), theme.foreground);
        let (hovered, stored) = (self.hovered, self.canvas_bounds.clone());
        let pixels = area.sides().into_iter()
            .flat_map(|(_, side)| (side.y..side.y + side.height).flat_map(move |y| (side.x..side.x + side.width).map(move |x| (x, y))))
            .map(|(x, y)| ((x - whole.x, y - whole.y), self.image.get_pixel(x, y).0))
            .collect::<Vec<_>>();

        let drawing = canvas(move |bounds, _, _| stored.set(bounds), move |bounds, _, window, _| {
            let square = |x: u32, y: u32, width: u32, height: u32| Bounds {
                origin: bounds.origin + point(px(x as f32 * zoom), px(y as f32 * zoom)),
                size: size(px(width as f32 * zoom), px(height as f32 * zoom)),
            };
            for ((x, y), [r, g, b, alpha]) in pixels {
                if alpha < 255 {
                    let half = px(zoom / 2.);
                    window.paint_quad(fill(square(x, y, 1, 1), light));
                    let corner = square(x, y, 1, 1).origin;
                    for offset in [point(px(0.), px(0.)), point(half, half)] {
                        window.paint_quad(fill(Bounds { origin: corner + offset, size: size(half, half) }, dark));
                    }
                }
                if alpha > 0 {
                    window.paint_quad(fill(square(x, y, 1, 1), to_hsla([r, g, b]).opacity(alpha as f32 / 255.)));
                }
            }
            for (_, side) in area.sides() {
                window.paint_quad(outline(square(side.x - whole.x, side.y - whole.y, side.width, side.height), outline_color, BorderStyle::Solid));
            }
            if let Some((x, y)) = hovered {
                window.paint_quad(outline(square(x - whole.x, y - whole.y, 1, 1), hover_color, BorderStyle::Solid));
            }
        }).size_full();

        div().id("skin-canvas")
            .w(px(whole.width as f32 * zoom)).h(px(whole.height as f32 * zoom))
            .cursor(CursorStyle::Crosshair)
            .child(drawing)
            .on_mouse_down(MouseButton::Left, cx.listener(|page, event: &MouseDownEvent, window, cx| page.press(event.position, window, cx)))
            .on_mouse_move(cx.listener(|page, event: &MouseMoveEvent, _, cx| page.drag(event, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|page, _, _, _| page.stroke = None))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|page, _, _, _| page.stroke = None))
            .on_hover(cx.listener(|page, hovered: &bool, _, cx| {
                if !*hovered {
                    page.hovered = None;
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    fn render_paint(&self, cx: &mut Context<Self>) -> Div {
        let side = self.hovered.and_then(|(x, y)| self.area().side_at(x, y)).map(|(side, _)| match side {
            crate::skin_edit::Side::Top => t::skin_editor::side::top(),
            crate::skin_edit::Side::Bottom => t::skin_editor::side::bottom(),
            crate::skin_edit::Side::Right => t::skin_editor::side::right(),
            crate::skin_edit::Side::Front => t::skin_editor::side::front(),
            crate::skin_edit::Side::Left => t::skin_editor::side::left(),
            crate::skin_edit::Side::Back => t::skin_editor::side::back(),
        });
        // The colors of the skin itself are the most useful ones
        let mut colors = Vec::new();
        for pixel in self.image.pixels().filter(|pixel| pixel[3] > 0) {
            let color = [pixel[0], pixel[1], pixel[2]];
            if !colors.contains(&color) {
                colors.push(color);
                if colors.len() == 24 {
                    break;
                }
            }
        }

        let parts = Part::ALL.into_iter().enumerate().map(|(index, part)| {
            choice(Button::new(("part", index)).small(), self.part == part).child(button_text(part_title(part)))
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.part = part;
                    page.hovered = None;
                    page.stroke = None;
                    cx.notify();
                }))
        }).collect::<Vec<_>>();
        let depths = Depth::ALL.into_iter().enumerate().map(|(index, depth)| {
            let (icon, label) = match depth {
                Depth::Inner => (UnluckyIcon::User, t::skin_editor::depth::inner()),
                Depth::Outer => (UnluckyIcon::Layers, t::skin_editor::depth::outer()),
            };
            switch_tab(&self.depth_highlight, index, self.depth == depth, icon, label, cx.theme())
                .on_press(cx.listener(move |page, _, _, cx| {
                    page.depth = depth;
                    page.hovered = None;
                    page.stroke = None;
                    cx.notify();
                }))
        }).collect::<Vec<_>>();
        let tools = Tool::ALL.into_iter().enumerate().map(|(index, tool)| {
            choice(Button::new(("tool", index)), self.tool == tool).icon(tool.icon()).tooltip(tool.title())
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.tool = tool;
                    page.stroke = None;
                    cx.notify();
                }))
        }).collect::<Vec<_>>();

        panel(cx.theme()).w(px(CANVAS_SIZE.0 + 34.))
            .child(h_flex().w_full().gap_1().flex_wrap().children(parts))
            .child(h_flex().w_full().gap_3().justify_between().flex_wrap()
                .child(switch_bar(&self.depth_highlight, cx.theme()).children(depths))
                .child(h_flex().gap_1().children(tools)
                    .child(ColorPicker::new(&self.color).featured_colors(colors.into_iter().map(to_hsla).collect()))))
            .child(h_flex().w_full().h(px(CANVAS_SIZE.1)).justify_center().child(self.render_canvas(cx)))
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(side.unwrap_or(match self.depth {
                Depth::Inner => t::skin_editor::depth::inner_hint(),
                Depth::Outer => t::skin_editor::depth::outer_hint(),
            })))
    }

    fn render_layers(&self, draft: &SkinDraft, cx: &mut Context<Self>) -> Div {
        let count = draft.layers().len();
        let rows = draft.layers().iter().enumerate().rev().map(|(index, layer)| {
            let theme = cx.theme();
            let is_selected = self.selected_layer == Some(index);
            let icon = match layer.edit {
                Edit::Paint(_) => UnluckyIcon::Brush,
                Edit::Stamp { .. } => UnluckyIcon::Shirt,
                Edit::Filter { .. } => UnluckyIcon::WandSparkles,
            };
            let button = |id: &'static str, icon: UnluckyIcon| Button::new((id, index)).ghost().xsmall().icon(icon);
            v_flex().id(("layer", index)).w_full().p_2().gap_1().rounded(theme.radius).cursor_pointer()
                .bg(if is_selected { theme.primary.opacity(0.15) } else { theme.secondary })
                .when(layer.hidden, |this| this.opacity(0.6))
                .on_press(cx.listener(move |page, _, _, cx| {
                    page.selected_layer = Some(index);
                    cx.notify();
                }))
                .child(h_flex().w_full().gap_1()
                    .child(Icon::new(icon).small())
                    .child(div().flex_1().min_w_0().truncate().text_sm().child(layer_title(layer)))
                    .child(button("hide", if layer.hidden { UnluckyIcon::EyeOff } else { UnluckyIcon::Eye })
                        .tooltip(if layer.hidden { t::skin_editor::layer::show() } else { t::skin_editor::layer::hide() })
                        .on_click(cx.listener(move |page, _, _, cx| {
                            cx.stop_propagation();
                            page.change(|draft| draft.toggle_hidden(index), cx);
                        })))
                    .child(button("up", UnluckyIcon::ArrowUp).tooltip(t::skin_editor::layer::up()).disabled(index + 1 == count)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            cx.stop_propagation();
                            page.change(|draft| draft.swap(index, index + 1), cx);
                            page.selected_layer = Some(index + 1);
                        })))
                    .child(button("down", UnluckyIcon::ArrowDown).tooltip(t::skin_editor::layer::down()).disabled(index == 0)
                        .on_click(cx.listener(move |page, _, _, cx| {
                            cx.stop_propagation();
                            page.change(|draft| draft.swap(index, index - 1), cx);
                            page.selected_layer = Some(index - 1);
                        })))
                    .child(button("remove", UnluckyIcon::Trash2).tooltip(t::skin_editor::layer::remove())
                        .on_click(cx.listener(move |page, _, _, cx| {
                            cx.stop_propagation();
                            page.change(|draft| draft.remove(index), cx);
                            page.selected_layer = None;
                        }))))
                .when_some(self.amounts.get(index).and_then(Option::as_ref), |this, (slider, _)| this.child(Slider::new(slider)))
        }).collect::<Vec<_>>();

        panel(cx.theme())
            .child(h_flex().w_full().justify_between()
                .child(section_header(UnluckyIcon::Layers, t::skin_editor::layer::title(), Some(count), cx.theme()))
                .when(count > 0, |this| this.child(Button::new("clear").ghost().small().child(button_text(t::skin_editor::layer::clear()))
                    .on_click(cx.listener(|page, _, _, cx| page.change(SkinDraft::clear, cx))))))
            .when(count == 0, |this| this.child(
                div().text_sm().text_color(cx.theme().muted_foreground).child(t::skin_editor::layer::none())))
            .children(rows)
    }

    fn render_filters(&self, cx: &mut Context<Self>) -> Div {
        let filters = [Filter::Greyscale, Filter::Sepia, Filter::Invert, Filter::Lighten, Filter::Darken, Filter::Tint(self.current_color(cx))];
        let buttons = filters.into_iter().enumerate().map(|(index, filter)| {
            Button::new(("filter", index)).small().child(button_text(filter_title(filter))).on_click(cx.listener(move |page, _, _, cx| {
                let scope = if page.only_this_part { Scope::Part(page.part) } else { Scope::Everything };
                // At full strength these two leave a single color
                let amount = if matches!(filter, Filter::Lighten | Filter::Darken) { 0.3 } else { 1. };
                page.change(|draft| draft.add([Layer::new(Edit::Filter { filter, amount, scope })]), cx);
            }))
        }).collect::<Vec<_>>();
        let scopes = [
            (UnluckyIcon::Shirt, t::skin_editor::filter::everything()),
            (UnluckyIcon::User, t::skin_editor::filter::this_part()),
        ].into_iter().enumerate().map(|(index, (icon, label))| {
            switch_tab(&self.scope_highlight, index, self.only_this_part == (index == 1), icon, label, cx.theme())
                .flex_auto().min_w_0().justify_center().px_1().gap_1()
                .on_press(cx.listener(move |page, _, _, cx| {
                    page.only_this_part = index == 1;
                    cx.notify();
                }))
        }).collect::<Vec<_>>();

        panel(cx.theme())
            .child(section_header(UnluckyIcon::WandSparkles, t::skin_editor::filter::title(), None, cx.theme()))
            .child(switch_bar(&self.scope_highlight, cx.theme()).w_full().children(scopes))
            .child(h_flex().w_full().gap_2().flex_wrap().children(buttons))
    }

    fn render_presets(&self, draft: &SkinDraft, cx: &mut Context<Self>) -> Div {
        let built_in = self.built_in.iter().map(|(id, preset)| (SharedString::from(preset_title(id)), preset));
        let own = self.presets.iter().map(|preset| (SharedString::from(preset.name.clone()), preset));
        let buttons = built_in.chain(own).enumerate().map(|(index, (name, preset))| {
            let layers = preset.named_layers(&name);
            Button::new(("preset", index)).small().child(button_text(name)).on_click(cx.listener(move |page, _, _, cx| {
                page.change(|draft| draft.add(layers.clone()), cx);
            }))
        }).collect::<Vec<_>>();
        let can_save = !draft.layers().is_empty() && !self.preset_name.read(cx).value().trim().is_empty();
        let folder = self.preset_folder.clone();

        panel(cx.theme())
            .child(h_flex().w_full().justify_between()
                .child(section_header(UnluckyIcon::Snowflake, t::skin_editor::preset::title(), None, cx.theme()))
                .when(!self.presets.is_empty(), |this| this.child(
                    Button::new("preset-folder").ghost().small().icon(UnluckyIcon::FolderOpen).tooltip(t::storage::open_folder())
                        .on_click(move |_, window, cx| crate::open_folder(&folder, window, cx)))))
            .child(h_flex().w_full().gap_2().flex_wrap().children(buttons))
            .child(h_flex().w_full().gap_2()
                .child(div().flex_1().min_w_0().child(Input::new(&self.preset_name)))
                .child(Button::new("save-preset").child(button_text(t::skin_editor::preset::save())).disabled(!can_save)
                    .on_click(cx.listener(|page, _, window, cx| page.save_as_preset(window, cx)))))
    }
}

impl Page for SkinEditorPage {
    fn controls(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }

    fn scrollable(&self, _cx: &App) -> bool {
        false
    }
}

impl Render for SkinEditorPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.draft.is_none() {
            return self.render_start(cx);
        }
        let Some(draft) = &self.draft else { return Empty.into_any_element() };
        v_flex().w_full().flex_1().min_h_0().p_4().gap_4()
            .child(self.render_toolbar(draft, cx))
            .child(h_flex().w_full().flex_1().min_h_0().gap_4()
                .child(panel(cx.theme()).w_auto().h_full().child(self.model.clone()))
                .child(div().flex_1().min_w_0().h_full().child(v_flex().id("skin-editor-scroll").size_full().overflow_y_scrollbar()
                    .child(h_flex().w_full().flex_none().items_start().gap_4().flex_wrap()
                        .child(self.render_paint(cx))
                        .child(v_flex().flex_1().min_w(px(280.)).gap_4()
                            .child(self.render_layers(draft, cx))
                            .child(self.render_filters(cx))
                            .child(self.render_presets(draft, cx)))))))
            .into_any_element()
    }
}
