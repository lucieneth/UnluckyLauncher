use std::{path::Path, sync::Arc};

use bridge::{
    handle::BackendHandle, instance::InstanceID, message::{LogFiles, MessageToBackend}
};
use gpui::{prelude::*, *};
use crate::component::controls::Button;
use crate::component::select::{Select, SelectEvent, SelectState};
use gpui_component::{
    h_flex, spinner::Spinner, v_flex, ActiveTheme as _, Sizable
};

use crate::{component::{named_dropdown::{DropdownName, NamedDropdown, NamedDropdownItem}, readonly_text_field::{ReadonlyTextField, ReadonlyTextFieldWithControls}}, entity::instance::InstanceEntry, icon::UnluckyIcon, root};

pub struct InstanceLogsSubpage {
    instance: InstanceID,
    backend_handle: BackendHandle,
    log_content: Option<Entity<ReadonlyTextFieldWithControls>>,
    no_available_logs: bool,
    available_logs: Option<Entity<SelectState<NamedDropdown<Arc<Path>>>>>,
    clean_old_logs_text: Option<SharedString>,
    last_selected_path: Option<Arc<Path>>,
    _read_log_task: Option<Task<()>>,
    _get_log_files_task: Task<()>,
    _dropdown_change_subscrption: Option<Subscription>,
}

impl InstanceLogsSubpage {
    pub fn new(
        instance: &Entity<InstanceEntry>,
        backend_handle: BackendHandle,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let instance = instance.read(cx);
        let instance_id = instance.id;

        let mut this = Self {
            instance: instance_id,
            backend_handle,
            log_content: None,
            no_available_logs: false,
            available_logs: None,
            clean_old_logs_text: None,
            last_selected_path: None,
            _read_log_task: None,
            _get_log_files_task: Task::ready(()),
            _dropdown_change_subscrption: None,
        };

        this.get_log_files(window, cx);

        this
    }
}

impl InstanceLogsSubpage {
    fn open_log(&mut self, selected: Option<Arc<Path>>, window: &mut Window, cx: &mut Context<Self>) {
        let page = self;

        if selected == page.last_selected_path {
            return;
        }
        page.last_selected_path = selected.clone();

        if let Some(selected) = selected {
            let (send, mut recv) = tokio::sync::mpsc::channel::<Arc<str>>(256);

            let text_field = cx.new(move |_| ReadonlyTextField::default());

            let text_field2 = text_field.clone();
            page._read_log_task = Some(cx.spawn(async move |_, cx| {
                while let Some(message) = recv.recv().await {
                    let _ = cx.update_entity(&text_field2, |text_field, _| {
                        text_field.add(message);
                    });
                }
                let _ = cx.update_entity(&text_field2, |text_field, _| {
                    text_field.shrink_to_fit();
                });
            }));

            page.backend_handle.send(MessageToBackend::ReadLog {
                path: selected.clone(),
                send,
            });

            let backend_handle = page.backend_handle.clone();
            page.log_content = Some(cx.new(move |cx| {
                ReadonlyTextFieldWithControls::new(text_field, Box::new(move |div| {
                    let backend_handle = backend_handle.clone();
                    let selected = selected.clone();
                    div.child(Button::new("upload").label(t::instance::logs::upload::label()).on_click(move |_, window, cx| {
                        root::upload_log_file(selected.clone(), &backend_handle, window, cx);
                    }))
                }), window, cx)
            }));
        } else {
            page._read_log_task = None;
            page.log_content = None;
        }

        cx.notify();
    }

    pub fn get_log_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.no_available_logs = false;
        self.log_content = None;
        self.available_logs = None;
        self.clean_old_logs_text = None;
        self.last_selected_path = None;
        self._read_log_task = None;
        self._dropdown_change_subscrption = None;

        let (send, recv) = tokio::sync::oneshot::channel();
        self._get_log_files_task = cx.spawn_in(window, async move |page, cx| {
            let result: LogFiles = recv.await.unwrap_or_else(|_| LogFiles { paths: Vec::new(), total_gzipped_size: 0 });
            let _ = page.update_in(cx, move |page, window, cx| {
                if result.paths.is_empty() {
                    page.no_available_logs = true;
                } else {
                    let result_paths = result.paths.clone();
                    let items = result.paths.into_iter().filter_map(|path| {
                        Some(NamedDropdownItem {
                            name: DropdownName::new(Arc::from(path.file_name()?.to_string_lossy())),
                            item: path,
                        })
                    }).collect();

                    let dropdown = NamedDropdown::create(items, window, cx);

                    let _dropdown_change_subscrption = cx.subscribe_in(&dropdown, window, move |page, entity, _: &SelectEvent<NamedDropdown<Arc<Path>>>, window, cx| {
                        let selected = entity.read(cx).selected_value().cloned();
                        page.open_log(selected, window, cx);
                    });

                    page._dropdown_change_subscrption = Some(_dropdown_change_subscrption);
                    // Open the newest log right away, which is what people come here for.
                    let latest = latest_log(&result_paths);
                    if let Some(latest) = latest {
                        dropdown.update(cx, |state, cx| state.set_selected_value(&latest, window, cx));
                        page.open_log(Some(latest), window, cx);
                    }
                    page.available_logs = Some(dropdown);

                    if result.total_gzipped_size > 0 {
                        let bytes = result.total_gzipped_size;
                        let string = if bytes < 1000*10 {
                            t::instance::logs::cleanup::bytes(bytes)
                        } else if bytes < 1000*1000*10 {
                            t::instance::logs::cleanup::kb(bytes/1000)
                        } else if bytes < 1000*1000*1000*10 {
                            t::instance::logs::cleanup::mb(bytes/1000/1000)
                        } else {
                            t::instance::logs::cleanup::gb(bytes/1000/1000/1000)
                        };
                        page.clean_old_logs_text = Some(string.into());
                    }
                }
                cx.notify();
            });
        });

        self.backend_handle.send(MessageToBackend::GetLogFiles {
            instance: self.instance,
            channel: send,
        });
    }
}

impl Render for InstanceLogsSubpage {
    fn render(&mut self, _window: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        let theme = cx.theme();

        let mut header = h_flex()
            .gap_3()
            .mb_3()
            .child(div().font_family(crate::interface_config::HEADING_FONT).font_weight(FontWeight::BOLD).text_lg().child(t::instance::logs::title()));

        let mut content = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .rounded(theme.radius_lg)
            .when(!self.no_available_logs, |this| this
                .overflow_hidden()
                .bg(theme.popover.opacity(0.8))
                .border_1()
                .border_color(theme.border));

        if self.no_available_logs {
            content = content.child(h_flex().justify_center().items_center().size_full().p_6().child(
                crate::component::empty_state::EmptyState::new(crate::icon::UnluckyIcon::Scroll, t::instance::logs::none())
                    .hint(t::empty::logs_hint()),
            ));
        } else {
            if let Some(available_logs) = self.available_logs.as_ref() {
                header = header.child(Select::new(&available_logs).small().mt_0p5().placeholder(t::instance::logs::select_file()));
            } else {
                content = content.child(h_flex().justify_center().size_full().text_lg().gap_3().child(t::instance::logs::loading()).child(Spinner::new()));
            }

            if let Some(log_content) = self.log_content.clone() {
                content = content.child(log_content);
            } else if self.available_logs.is_some() {
                content = content.child(h_flex().justify_center().size_full().text_lg()
                    .gap_2()
                    .child(UnluckyIcon::ArrowUp)
                    .child(t::instance::logs::select_file())
                    .child(UnluckyIcon::ArrowUp));
            }
        }

        if let Some(clean_old_logs_text) = self.clean_old_logs_text.clone() {
            header = header.child(Button::new("cleanold").label(clean_old_logs_text).compact().small().on_click({
                let backend_handle = self.backend_handle.clone();
                let instance = self.instance.clone();
                cx.listener(move |this, _, window, cx| {
                    backend_handle.send(MessageToBackend::CleanupOldLogFiles { instance });
                    this.get_log_files(window, cx);
                })
            }));
        }

        v_flex().px_6().pt_5().pb_4().size_full().child(header).child(content)
    }
}

fn latest_log(paths: &[Arc<Path>]) -> Option<Arc<Path>> {
    paths.iter().find(|p| p.file_name().is_some_and(|n| n == "latest.log")).cloned()
}
