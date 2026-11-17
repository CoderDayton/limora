use super::{Shell, sessions::Place};
use crate::desktop::{
    agent_launch::{self, DEFAULT_KEY, Launcher},
    components::{chip, glyph, icon_button, menu, menu_item, menu_separator, meta, zpx},
    programs,
    settings_catalog::Item,
    theme::{icon, radius, size, space, token},
    workspace,
};
use gpui::{
    Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, deferred, div, img, prelude::FluentBuilder,
};
use std::path::PathBuf;

const MENU_WIDTH: f32 = 260.;

pub(super) fn agent_row(id: impl Into<SharedString>, launcher: &Launcher) -> Stateful<Div> {
    div()
        .id(gpui::ElementId::Name(id.into()))
        .h(zpx(size::ROW))
        .px(zpx(space::S10))
        .flex()
        .items_center()
        .gap(zpx(space::S10))
        .rounded(zpx(radius::SM))
        .cursor_pointer()
        .text_size(zpx(size::SMALL))
        .text_color(token::text_secondary())
        .hover(|row| row.bg(token::hover()))
        .child(
            img(programs::icon(launcher.program))
                .size(zpx(size::ICON_SMALL))
                .flex_none(),
        )
        .child(div().flex_1().min_w_0().truncate().child(launcher.label))
}

pub(super) fn agent_chip(
    id: impl Into<SharedString>,
    launcher: Option<&Launcher>,
    on: bool,
) -> Stateful<Div> {
    let id = gpui::ElementId::Name(id.into());
    let base = chip(id, on).gap(zpx(space::S6)).text_size(zpx(size::SMALL));
    match launcher {
        Some(launcher) => base
            .child(
                img(programs::icon(launcher.program))
                    .size(zpx(size::ICON_SMALL))
                    .flex_none(),
            )
            .child(launcher.label),
        None => base
            .child(glyph(icon::TERMINAL, size::ICON_SMALL, token::text_muted()))
            .child(workspace::login_shell().unwrap_or("Shell").to_owned()),
    }
}

impl Shell {
    pub(super) fn agents_installed(&self) -> Option<Vec<&'static Launcher>> {
        agent_launch::known()
    }

    pub(super) fn look_for_agents(&mut self, cx: &mut Context<Self>) {
        if self.agents_probing || !agent_launch::stale() {
            return;
        }
        self.agents_probing = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .spawn(async { agent_launch::installed() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.agents_probing = false;
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn preferred_agent(&self) -> Option<&'static Launcher> {
        let installed = self.agents_installed().unwrap_or_default();
        agent_launch::preferred(
            &installed,
            &self.settings.text(DEFAULT_KEY),
            self.last_agent.as_deref(),
        )
    }

    pub(super) fn start_agent(
        &mut self,
        launcher: &'static Launcher,
        folder: Option<PathBuf>,
        beside: Option<(u64, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typed = agent_launch::command(launcher, &self.settings.text(launcher.args_key));
        self.last_agent = Some(launcher.program.to_owned());
        self.new_tab_menu = false;
        self.launcher = false;
        self.persist_soon(cx);
        let cwd = folder.or_else(|| self.space_cwd());
        let space = self.space_path.clone();
        self.start_typed(cwd, space, Place::Tab(beside), Some(typed), window, cx);
    }

    pub(super) fn shows_setting(&self, item: &Item) -> bool {
        if !item.key.starts_with("agents.args.") {
            return true;
        }
        self.agents_installed().is_none_or(|installed| {
            installed
                .iter()
                .any(|launcher| launcher.args_key == item.key)
        })
    }

    pub(super) fn toggle_new_tab_menu(&mut self, cx: &mut Context<Self>) {
        self.new_tab_menu = !self.new_tab_menu;
        if self.new_tab_menu {
            self.look_for_agents(cx);
        }
        cx.notify();
    }

    pub(super) fn agent_list(
        &self,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let Some(installed) = self.agents_installed() else {
            return vec![
                meta("Looking for agents…")
                    .px(zpx(space::S10))
                    .into_any_element(),
            ];
        };
        if installed.is_empty() {
            return vec![
                meta("No agents found on your shell's PATH")
                    .px(zpx(space::S10))
                    .into_any_element(),
            ];
        }
        installed
            .into_iter()
            .map(|launcher| {
                agent_row(format!("{id}-{}", launcher.program), launcher)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.start_agent(launcher, None, None, window, cx)
                    }))
                    .into_any_element()
            })
            .collect()
    }

    pub(super) fn new_tab_agents(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.new_tab_menu;
        div()
            .h_full()
            .flex()
            .items_center()
            .relative()
            .child(
                icon_button("new-tab-agents", icon::CHEVRON_DOWN)
                    .compact()
                    .toggled(open)
                    .when(!open, |button| button.tooltip("New shell or agent"))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_new_tab_menu(cx))),
            )
            .when(open, |anchor| {
                anchor.child(
                    deferred(
                        div()
                            .absolute()
                            .top(zpx(size::HEADER - space::S6))
                            .left_0()
                            .child(self.new_tab_menu_popup(cx)),
                    )
                    .with_priority(2),
                )
            })
    }

    fn new_tab_menu_popup(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shell = workspace::login_shell().unwrap_or("shell");
        menu("new-tab-menu", MENU_WIDTH)
            .child(
                menu_item(
                    "new-tab-shell",
                    icon::TERMINAL,
                    format!("New {shell}"),
                    false,
                )
                .child(div().flex_1())
                .child(meta("Ctrl+Shift+T"))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.new_tab_menu = false;
                    this.new_tab(window, cx);
                })),
            )
            .child(menu_separator())
            .children(self.agent_list("new-tab-agent", cx))
    }
}
