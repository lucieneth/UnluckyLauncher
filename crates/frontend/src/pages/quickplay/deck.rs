//! The Java page in Deck mode: the game, its latest worlds and its servers fit on one screen, in sizes that
//! can be read and touched on a 7" display. All instances follow further down.

use super::*;
use crate::pages::instance::instance_page::InstanceSubpageType;

const WORLDS: usize = 4;
const SERVERS: usize = 5;
const GAP: f32 = 12.;
const SERVER_GAP: f32 = 8.;
pub(super) const PLAY_HEIGHT: Pixels = px(60.);

/// What is left for the worlds and servers on a screen of this height.
fn lists_height(screen: Pixels) -> Pixels {
    /// The title bar, the instance with its Play button, the headings and the space between them
    const ABOVE: Pixels = px(57. + 236. + 16. + 44. + 8.);
    const BELOW: Pixels = px(16.);
    (screen - ABOVE - BELOW - px(crate::deck::HINTS_HEIGHT)).max(px(260.))
}

impl QuickplayPage {
    pub(super) fn render_deck(&self, entry: &InstanceEntry, instances: &[Entity<InstanceEntry>], window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let height = lists_height(window.viewport_size().height);
        v_flex()
            .w_full()
            .px_6()
            .pb_6()
            .gap_4()
            .child(self.render_hero(entry, instances, cx))
            .child(h_flex()
                .w_full()
                .items_start()
                .gap_6()
                .child(v_flex().flex_1().min_w_0().child(self.deck_worlds(entry, height, cx)))
                .child(v_flex().flex_1().min_w_0().child(self.deck_servers(entry, height, cx))))
            .child(div().pt_4().child(self.instances_section.clone()))
            .into_any_element()
    }

    /// A heading, with a button to the whole list when it doesn't fit here.
    fn deck_section(
        id: &'static str, icon: UnluckyIcon, title: impl Into<SharedString>, count: Option<usize>, shown: usize,
        height: Pixels, entry: &InstanceEntry, body: AnyElement, cx: &App,
    ) -> AnyElement {
        let name = entry.name.clone();
        let all = count.filter(|count| *count > shown).map(|count| Button::new(id)
            .outline()
            .h(px(44.))
            .px_4()
            .label(t::deck::all(count))
            .on_click(move |_, window, cx| {
                InterfaceConfig::get_mut(cx).instance_subpage = InstanceSubpageType::Quickplay;
                root::switch_page(ui::PageType::InstancePage { name: name.clone() }, &[ui::PageType::Quickplay], window, cx);
            }));
        v_flex()
            .w_full()
            .gap_2()
            .child(h_flex().h(px(44.)).justify_between().child(section_header(icon, title, count, cx.theme())).children(all))
            .child(v_flex().w_full().h(height).child(body))
            .into_any_element()
    }

    fn deck_worlds(&self, entry: &InstanceEntry, height: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let worlds = entry.worlds.read(cx).clone();
        let count = worlds.as_ref().map(|worlds| worlds.len());
        let body = match worlds {
            None => loading(cx.theme()),
            Some(worlds) if worlds.is_empty() => crate::component::empty_state::EmptyState::new(UnluckyIcon::Globe, t::quickplay::no_worlds())
                .hint(t::empty::worlds_hint()).compact().into_any_element(),
            Some(worlds) => {
                let mut worlds: Vec<_> = worlds.iter().collect();
                worlds.sort_by_key(|world| std::cmp::Reverse(world.last_played));
                let can_launch = can_launch(entry);
                let card_height = (height - px(GAP)) / 2.;
                let cards: Vec<AnyElement> = worlds.into_iter().take(WORLDS).enumerate()
                    .map(|(index, world)| self.render_world_card(entry, world, index, can_launch, Some(card_height), cx))
                    .collect();
                div().w_full().grid().grid_cols(2).gap(px(GAP)).children(cards).into_any_element()
            },
        };
        Self::deck_section("deck-all-worlds", UnluckyIcon::Globe, t::instance::worlds(), count, WORLDS, height, entry, body, cx)
    }

    fn deck_servers(&self, entry: &InstanceEntry, height: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let servers = entry.servers.read(cx).clone();
        let count = servers.as_ref().map(|servers| servers.len());
        let body = match servers {
            None => loading(cx.theme()),
            Some(servers) if servers.is_empty() => crate::component::empty_state::EmptyState::new(UnluckyIcon::Server, t::quickplay::no_servers())
                .hint(t::empty::servers_hint()).compact().into_any_element(),
            Some(servers) => {
                let can_launch = can_launch(entry);
                let row_height = (height - px(SERVER_GAP) * (SERVERS - 1) as f32) / SERVERS as f32;
                let rows: Vec<AnyElement> = servers.iter().take(SERVERS).enumerate()
                    .map(|(index, server)| self.render_server_row(entry, server, index, can_launch, Some(row_height), cx))
                    .collect();
                v_flex().w_full().gap(px(SERVER_GAP)).children(rows).into_any_element()
            },
        };
        Self::deck_section("deck-all-servers", UnluckyIcon::Server, t::instance::servers(), count, SERVERS, height, entry, body, cx)
    }
}

fn can_launch(entry: &InstanceEntry) -> bool {
    entry.status == InstanceStatus::NotRunning && entry.launch.is_none()
}

/// The whole card starts the game, there is no small button to aim for.
pub(super) fn pressable(
    id: impl Into<ElementId>, card: impl IntoElement, enabled: bool, on_press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let card = div().id(id).w_full().child(card);
    if enabled { card.cursor_pointer().on_press(on_press) } else { card.opacity(0.6) }.into_any_element()
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn everything_fits_the_deck() {
        for screen in [800., 720.] {
            let height = lists_height(px(screen)).as_f32();
            assert!(57. + 236. + 16. + 44. + 8. + height + crate::deck::HINTS_HEIGHT <= screen);
            // Big enough to touch: 7 mm on the display of the Deck
            assert!((height - SERVER_GAP * 4.) / 5. >= 52.);
        }
    }
}
