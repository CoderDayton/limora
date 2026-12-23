//! The app's GitHub login, and what is read with it that belongs to no one
//! panel. The PRs tab, a pull request's tab and the clone dialog all use
//! the one kept here.
mod client;
pub(crate) mod repos;
mod sign_in;

use crate::desktop::{
    shell::Shell,
    ui::components::{Changed, InputState},
};
use client::KEYRING;
pub(crate) use client::{Client, Error, Origin};
use gpui::{AppContext, Context, Entity, Subscription, Window};
use repos::Repository;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    /// Not looked for yet.
    Unknown,
    Looking,
    In,
    Out,
}

pub(crate) struct Account {
    pub(crate) client: Client,
    access: Access,
    /// The pasted token, while it is typed and checked.
    token: Entity<InputState>,
    checking: bool,
    token_error: Option<String>,
    _change: Subscription,
    /// The login's repositories, the last pushed to first, once read.
    repos: Option<Vec<Repository>>,
    listing: bool,
}

impl Account {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let token = cx.new(|cx| InputState::new("Paste a token", window, cx));
        let change = cx.subscribe_in(&token, window, |this: &mut Shell, _, _: &Changed, _, cx| {
            this.github.token_error = None;
            cx.notify()
        });
        Self {
            client: Client::default(),
            access: Access::Unknown,
            token,
            checking: false,
            token_error: None,
            _change: change,
            repos: None,
            listing: false,
        }
    }

    pub(crate) fn access(&self) -> Access {
        self.access
    }

    pub(crate) fn repos(&self) -> Option<&[Repository]> {
        self.repos.as_deref()
    }

    pub(crate) fn listing(&self) -> bool {
        self.listing
    }
}

impl Shell {
    /// Look for a login on this machine, then in the keyring.
    pub(crate) fn find_login(&mut self, cx: &mut Context<Self>) {
        if self.github.access == Access::Looking {
            return;
        }
        self.github.access = Access::Looking;
        cx.notify();
        let client = self.github.client.clone();
        cx.spawn(async move |this, cx| {
            let finder = client.clone();
            let mut found = cx
                .background_executor()
                .spawn(async move { finder.find() })
                .await;
            if !found && let Ok(saved) = this.update(cx, |_, cx| cx.read_credentials(KEYRING)) {
                // No keyring reads as no login: the user is asked for one.
                found = matches!(saved.await, Ok(Some((_, token))) if client.restore(&token));
            }
            let _ = this.update(cx, |this, cx| this.signed(found, cx));
        })
        .detach();
    }

    fn signed(&mut self, found: bool, cx: &mut Context<Self>) {
        self.github.access = if found { Access::In } else { Access::Out };
        if !found {
            self.github.repos = None;
        }
        self.pulls_signed(found, cx);
        self.clone_signed(cx);
        cx.notify();
    }

    /// Check the pasted token, then keep it in the system keyring.
    fn submit_token(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = self.github.token.read(cx).text().trim().to_owned();
        if token.is_empty() || self.github.checking {
            return;
        }
        self.github.checking = true;
        self.github.token_error = None;
        cx.notify();
        let client = self.github.client.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (check, given) = (client.clone(), token.clone());
            let checked = cx
                .background_executor()
                .spawn(async move { check.try_token(&given) })
                .await;
            let name = match checked {
                Ok(name) => name,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.github.checking = false;
                        this.github.token_error = Some(error.to_string());
                        cx.notify();
                    });
                    return;
                }
            };
            let Ok(saving) = this.update_in(cx, |this, window, cx| {
                this.github.checking = false;
                let input = this.github.token.clone();
                input.update(cx, |input, cx| input.clear(cx));
                if this.dialog.is_none() {
                    this.focus_pane(window, cx);
                } else {
                    this.focus_clone(window, cx);
                }
                this.signed(true, cx);
                cx.write_credentials(KEYRING, &name, token.as_bytes())
            }) else {
                return;
            };
            if saving.await.is_err() {
                let _ = this.update(cx, |this, cx| {
                    let text = "Signed in until limora closes: no system keyring to keep it in";
                    this.error = Some(text.into());
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Forget the token limora keeps; other programs' logins stay.
    pub(crate) fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.github.client.forget();
        self.github.access = Access::Out;
        self.github.repos = None;
        self.pulls_signed_out();
        let deleting = cx.delete_credentials(KEYRING);
        cx.spawn(async move |this, cx| {
            if let Err(error) = deleting.await {
                let _ = this.update(cx, |this, cx| {
                    this.error = Some(format!("The token is still in the keyring: {error}"));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// Read the login's repositories, looking for a login first if need be.
    /// What was read before stays up meanwhile.
    pub(crate) fn load_repos(&mut self, cx: &mut Context<Self>) {
        match self.github.access {
            Access::Unknown => return self.find_login(cx),
            Access::Looking | Access::Out => return,
            Access::In => {}
        }
        if self.github.listing {
            return;
        }
        self.github.listing = true;
        cx.notify();
        let client = self.github.client.clone();
        cx.spawn(async move |this, cx| {
            let read = cx
                .background_executor()
                .spawn(async move { repos::mine(&client) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.github.listing = false;
                match read {
                    Ok(repos) if this.github.access == Access::In => {
                        this.github.repos = Some(repos);
                    }
                    Err(Error::SignedOut) => this.find_login(cx),
                    // Typing an address works without the list.
                    Ok(_) | Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
}
