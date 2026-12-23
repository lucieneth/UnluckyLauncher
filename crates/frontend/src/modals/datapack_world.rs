//! Datapacks live inside a world, not in a folder of the instance, so installing one needs a world to put it into.

use std::sync::Arc;

use bridge::{handle::BackendHandle, instance::{InstancePath, InstanceWorldSummary}, message::MessageToBackend, safe_path::SafePath, serial::AtomicOptionSerial};
use gpui::{prelude::*, *};
use gpui_component::{h_flex, spinner::Spinner, ActiveTheme, IndexPath};

use crate::{
    component::select::{SearchableVec, Select, SelectItem, SelectState},
    entity::instance::InstanceEntry,
};

#[derive(Default)]
pub struct DatapackWorld {
    serial: AtomicOptionSerial,
    worlds: Option<Arc<[InstanceWorldSummary]>>,
    select_state: Option<Entity<SelectState<SearchableVec<WorldItem>>>>,
}

impl DatapackWorld {
    /// Path of the chosen world, relative to the saves folder.
    pub fn selected(&self, cx: &App) -> Option<SafePath> {
        self.select_state.as_ref()?.read(cx).selected_value().cloned()
    }

    pub fn render(
        &mut self,
        instance: &InstanceEntry,
        backend_handle: &BackendHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        instance.worlds_state.set_observed();
        if instance.worlds_state.should_load() {
            backend_handle.send_with_serial(MessageToBackend::RequestLoadWorlds { id: instance.id }, &self.serial);
        }

        let Some(worlds) = instance.worlds.read(cx).clone() else {
            return h_flex().gap_2().child(Spinner::new()).child(t::datapack::world()).into_any_element();
        };

        if worlds.is_empty() {
            self.select_state = None;
            self.worlds = Some(worlds);
            return div().text_sm().text_color(cx.theme().warning).child(t::datapack::no_worlds()).into_any_element();
        }

        let unchanged = self.worlds.as_ref().is_some_and(|previous| Arc::ptr_eq(previous, &worlds));
        let select_state = match &self.select_state {
            Some(select_state) if unchanged => select_state.clone(),
            _ => {
                let previous = self.selected(cx);
                let items = world_items(&worlds);
                let selected = match previous {
                    Some(previous) => items.iter().position(|item| item.path == previous),
                    None => (items.len() == 1).then_some(0),
                };
                let select_state = cx.new(|cx| {
                    let mut state = SelectState::new(SearchableVec::new(items), None, window, cx).searchable(true);
                    if let Some(index) = selected {
                        state.set_selected_index(Some(IndexPath::default().row(index)), window, cx);
                    }
                    state
                });
                self.select_state = Some(select_state.clone());
                self.worlds = Some(worlds);
                select_state
            },
        };

        Select::new(&select_state)
            .title_prefix(format!("{}: ", t::datapack::world()))
            .placeholder(t::datapack::select_world())
            .search_placeholder(t::common::search())
            .into_any_element()
    }
}

pub fn install_path(world: &SafePath, filename: &str) -> Option<InstancePath> {
    let filename = SafePath::new(filename)?;
    Some(InstancePath::InDotMinecraft(
        SafePath::new("saves")?.join(world).join(&SafePath::new("datapacks")?).join(&filename),
    ))
}

fn world_items(worlds: &[InstanceWorldSummary]) -> Vec<WorldItem> {
    worlds
        .iter()
        .map(|world| {
            let folder = world.relative_path.as_str();
            let shared_title = worlds.iter().filter(|other| other.title == world.title).count() > 1;
            let title = if world.title.trim().is_empty() {
                SharedString::new(folder)
            } else if shared_title {
                format!("{} ({folder})", world.title).into()
            } else {
                SharedString::new(world.title.clone())
            };
            WorldItem { title, path: world.relative_path.clone() }
        })
        .collect()
}

#[derive(Clone)]
struct WorldItem {
    title: SharedString,
    path: SafePath,
}

impl SelectItem for WorldItem {
    type Value = SafePath;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    // Not a glob import: gpui has its own `test` macro
    use bridge::{instance::{InstancePath, InstanceWorldSummary}, safe_path::SafePath};

    use super::{install_path, world_items};

    fn world(title: &str, folder: &str) -> InstanceWorldSummary {
        InstanceWorldSummary {
            title: title.into(),
            subtitle: "".into(),
            relative_path: SafePath::new(folder).unwrap(),
            last_played: 0,
            png_icon: None,
            game_mode: None,
            hardcore: false,
        }
    }

    #[test]
    fn datapack_goes_into_the_world() {
        let path = install_path(&SafePath::new("New World").unwrap(), "terralith.zip").unwrap();
        let InstancePath::InDotMinecraft(path) = path else { panic!("wrong kind of path") };
        assert_eq!(path.as_str(), "saves/New World/datapacks/terralith.zip");
        assert!(install_path(&SafePath::new("New World").unwrap(), "../../evil.zip").is_none());
    }

    #[test]
    fn worlds_with_the_same_name_show_their_folder() {
        let items = world_items(&[world("Home", "a"), world("Home", "b"), world("Other", "c"), world(" ", "d")]);
        let titles: Vec<&str> = items.iter().map(|item| item.title.as_ref()).collect();
        assert_eq!(titles, ["Home (a)", "Home (b)", "Other", "d"]);
    }
}
