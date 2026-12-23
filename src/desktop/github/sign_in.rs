//! Asking for a login, wherever one is needed.
use crate::desktop::{
    git::pulls::action,
    shell::Shell,
    ui::{
        components::{Input, glyph, modal_button, modal_notice, zpx},
        theme::{
            icon, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    Context, Div, FontWeight, ParentElement, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder,
};

const NEW_TOKEN: &str = "https://github.com/settings/tokens/new?scopes=repo&description=limora";

impl Shell {
    /// Callers set the size and padding.
    pub(crate) fn sign_in_card(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.github;
        let ready = !state.token.read(cx).is_empty() && !state.checking;
        div()
            .flex()
            .flex_col()
            .gap(zpx(space::S12))
            .child(glyph(icon::PULL, 28., token::text_muted()))
            .child(
                div()
                    .text_color(token::text())
                    .font_weight(FontWeight::MEDIUM)
                    .child("Sign in to GitHub"),
            )
            .child(
                div()
                    .text_size(zpx(size::META))
                    .line_height(zpx(size::META_LINE))
                    .text_color(token::text_muted())
                    .child(
                        "Create a token, then paste it here. It is kept in your system \
                         keyring. If you use GitHub's gh command, its login works too.",
                    ),
            )
            .child(
                div().flex().child(
                    action("token-new", icon::GLOBE, "Create a token", true)
                        .on_click(|_, _, cx| cx.open_url(NEW_TOKEN)),
                ),
            )
            .child(
                Input::new(&state.token)
                    .mono()
                    .invalid(state.token_error.is_some())
                    .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                        if event.keystroke.key == "enter" {
                            this.submit_token(window, cx);
                            cx.stop_propagation();
                        }
                    })),
            )
            .children(
                state
                    .token_error
                    .clone()
                    .map(|error| modal_notice(icon::PULL, error).text_size(zpx(size::META))),
            )
            .child(
                div()
                    .flex()
                    .gap(zpx(space::S8))
                    .child(
                        modal_button(
                            "token-use",
                            if state.checking {
                                "Checking…"
                            } else {
                                "Sign in"
                            },
                            Some(Tone::Accent),
                        )
                        .when(!ready, |button| button.opacity(0.45))
                        .on_click(cx.listener(|this, _, window, cx| this.submit_token(window, cx))),
                    )
                    .child(
                        modal_button("token-look", "Look again", None)
                            .on_click(cx.listener(|this, _, _, cx| this.find_login(cx))),
                    ),
            )
    }
}
