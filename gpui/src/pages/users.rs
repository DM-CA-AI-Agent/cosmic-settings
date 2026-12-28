//! User accounts: names, passwords, pictures and who is an administrator.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use cosmic_gpui::{
    Button, ButtonKind, TextInput, TextInputEvent, body, caption, card, heading, icon_button,
};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, Focusable, IntoElement, PathPromptOptions, Render,
    Subscription, Window, div, img, px,
};
use zbus_polkit::policykit1::{AuthorityProxy, CheckAuthorizationFlags, Subject};

use crate::ui;

#[allow(dead_code)]
#[path = "../../../cosmic-settings/src/pages/system/users/getent.rs"]
mod getent;

const DEFAULT_ICON: &str = "/usr/share/pixmaps/faces/pop-robot.png";
const ADMIN_ACTION: &str = "com.system76.CosmicSettings.Users.Admin";
/// AccountsService refuses pictures over 1 MiB, so larger ones are scaled.
const ICON_LIMIT: u64 = 900_000;
const ICON_SIZE: u32 = 512;

#[derive(Clone)]
struct User {
    id: u64,
    username: String,
    full_name: String,
    icon: Option<PathBuf>,
    admin: bool,
}

impl User {
    fn shown_name(&self) -> String {
        if self.full_name.is_empty() {
            self.username.clone()
        } else {
            self.full_name.clone()
        }
    }
}

fn valid_username(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= 31
        && chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The `UID_MIN` to `UID_MAX` of ordinary accounts, and the password scheme.
fn login_defs(text: &str) -> ((u64, u64), String) {
    let (mut min, mut max, mut method) = (1000, 60000, String::new());
    for line in text.lines() {
        let mut words = line.split_ascii_whitespace();
        match (words.next(), words.next()) {
            (Some("UID_MIN"), Some(value)) => min = value.parse().unwrap_or(min),
            (Some("UID_MAX"), Some(value)) => max = value.parse().unwrap_or(max),
            (Some("ENCRYPT_METHOD"), Some(value)) => method = value.to_owned(),
            _ => {}
        }
    }
    ((min, max), method)
}

fn read_login_defs() -> ((u64, u64), String) {
    let text = std::fs::File::open("/etc/login.defs")
        .map(|file| {
            BufReader::new(file)
                .lines()
                .map_while(Result::ok)
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    login_defs(&text)
}

/// The crypt(3) hash AccountsService stores. Schemes this can't produce get
/// bcrypt, which every current libcrypt verifies.
#[allow(deprecated)]
fn hash_password(plain: &str) -> Result<String, pwhash::error::Error> {
    match read_login_defs().1.as_str() {
        "SHA512" => pwhash::sha512_crypt::hash(plain),
        "SHA256" => pwhash::sha256_crypt::hash(plain),
        "MD5" => pwhash::md5_crypt::hash(plain),
        _ => pwhash::bcrypt::hash(plain),
    }
}

/// Asks polkit for the right to change accounts, then tries again, if
/// AccountsService turned `action` down.
async fn permitted<T, F: Future<Output = zbus::Result<T>>>(
    connection: &zbus::Connection,
    action: impl Fn() -> F,
) -> zbus::Result<T> {
    match action().await {
        Err(zbus::Error::MethodError(name, _, _))
            if name.as_str() == "org.freedesktop.Accounts.Error.PermissionDenied" =>
        {
            let authority = AuthorityProxy::new(connection).await?;
            let subject = Subject::new_for_pid(std::process::id(), None, None)
                .map_err(|error| zbus::Error::Failure(error.to_string()))?;
            authority
                .check_authorization(
                    &subject,
                    ADMIN_ACTION,
                    &HashMap::new(),
                    CheckAuthorizationFlags::ALLOW_USER_INTERACTION,
                    "",
                )
                .await
                .map_err(|error| zbus::Error::Failure(error.to_string()))?;
            action().await
        }
        result => result,
    }
}

async fn load() -> zbus::Result<Vec<User>> {
    let listed =
        tokio::task::spawn_blocking(|| (getent::passwd(read_login_defs().0), getent::group()));
    let (passwd, groups) = listed
        .await
        .map_err(|error| zbus::Error::Failure(error.to_string()))?;
    let sudo = groups.iter().find(|group| &*group.name == "sudo");
    let connection = zbus::Connection::system().await?;
    let mut users = Vec::new();
    for entry in passwd {
        let Ok(proxy) = accounts_zbus::UserProxy::from_uid(&connection, entry.uid).await else {
            continue;
        };
        let admin = match proxy.account_type().await {
            Ok(kind) => kind == 1,
            Err(_) => sudo.is_some_and(|group| group.users.contains(&entry.username)),
        };
        users.push(User {
            id: entry.uid,
            icon: proxy
                .icon_file()
                .await
                .ok()
                .map(PathBuf::from)
                .filter(|path| path.is_file()),
            username: entry.username.into(),
            full_name: entry.full_name.into(),
            admin,
        });
    }
    Ok(users)
}

enum Change {
    FullName(u64, String),
    Username(u64, String),
    Password(u64, String),
    Admin(u64, bool),
    Picture(u64, PathBuf),
    Delete(u64),
    Add {
        username: String,
        full_name: String,
        password: String,
        admin: bool,
    },
}

/// `picture`, or a smaller copy of it in a private file if it's too big. The
/// copy is removed when the returned guard is dropped.
fn fit(picture: &Path) -> Result<(PathBuf, Option<tempfile::NamedTempFile>), String> {
    let size = std::fs::metadata(picture)
        .map_err(|error| error.to_string())?
        .len();
    if size <= ICON_LIMIT {
        return Ok((picture.to_path_buf(), None));
    }
    let image = image::open(picture).map_err(|error| error.to_string())?;
    let mut copy = tempfile::Builder::new()
        .prefix("cosmic-settings-icon-")
        .suffix(".png")
        .tempfile()
        .map_err(|error| error.to_string())?;
    image
        .thumbnail(ICON_SIZE, ICON_SIZE)
        .write_to(&mut copy, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?;
    Ok((copy.path().to_path_buf(), Some(copy)))
}

async fn apply(change: Change) -> Result<(), String> {
    let text = |error: zbus::Error| error.to_string();
    let connection = zbus::Connection::system().await.map_err(text)?;
    let user = |id| accounts_zbus::UserProxy::from_uid(&connection, id);
    match change {
        Change::FullName(id, name) => {
            let user = user(id).await.map_err(text)?;
            permitted(&connection, || user.set_real_name(&name)).await
        }
        Change::Username(id, name) => {
            let user = user(id).await.map_err(text)?;
            permitted(&connection, || user.set_user_name(&name)).await
        }
        Change::Password(id, password) => {
            let hash = hash_password(&password).map_err(|error| error.to_string())?;
            let user = user(id).await.map_err(text)?;
            permitted(&connection, || user.set_password(&hash, "")).await
        }
        Change::Admin(id, admin) => {
            let user = user(id).await.map_err(text)?;
            let kind = i32::from(admin);
            permitted(&connection, || user.set_account_type(kind)).await
        }
        Change::Picture(id, picture) => {
            let (path, _copy) = fit(&picture)?;
            let path = path.to_str().ok_or("the picture's path is not UTF-8")?;
            let user = user(id).await.map_err(text)?;
            permitted(&connection, || user.set_icon_file(path)).await
        }
        Change::Delete(id) => {
            let accounts = accounts_zbus::AccountsProxy::new(&connection)
                .await
                .map_err(text)?;
            let id = i64::try_from(id).map_err(|error| error.to_string())?;
            // The home folder is kept.
            permitted(&connection, || accounts.delete_user(id, false)).await
        }
        Change::Add {
            username,
            full_name,
            password,
            admin,
        } => {
            let hash = hash_password(&password).map_err(|error| error.to_string())?;
            let accounts = accounts_zbus::AccountsProxy::new(&connection)
                .await
                .map_err(text)?;
            let path = permitted(&connection, || {
                accounts.create_user(&username, &full_name, i32::from(admin))
            })
            .await
            .map_err(text)?;
            let user = accounts_zbus::UserProxy::new(&connection, path)
                .await
                .map_err(text)?;
            user.set_password(&hash, "").await.map_err(text)?;
            if Path::new(DEFAULT_ICON).is_file()
                && let Err(error) = user.set_icon_file(DEFAULT_ICON).await
            {
                tracing::warn!(%error, "failed to give the new user a picture");
            }
            Ok(())
        }
    }
    .map_err(text)
}

/// The fields of the form that is open.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    AddUser,
    Password(u64),
}

struct Fields {
    full_name: Entity<TextInput>,
    username: Entity<TextInput>,
    password: Entity<TextInput>,
    confirm: Entity<TextInput>,
}

pub struct Users {
    runtime: tokio::runtime::Handle,
    users: Vec<User>,
    loaded: bool,
    own_id: u64,
    expanded: Option<u64>,
    removing: Option<u64>,
    form: Option<Form>,
    new_admin: bool,
    revealed: bool,
    /// Why the last change failed.
    error: Option<String>,
    /// For the form that is open.
    fields: Fields,
    /// For the expanded user.
    rename: Entity<TextInput>,
    handle: Entity<TextInput>,
    _inputs: Vec<Subscription>,
}

fn input(placeholder: String, cx: &mut Context<Users>) -> Entity<TextInput> {
    cx.new(|cx| TextInput::new(placeholder, cx))
}

fn secret(placeholder: String, cx: &mut Context<Users>) -> Entity<TextInput> {
    cx.new(|cx| TextInput::password(placeholder, cx))
}

fn typed(input: &Entity<TextInput>, cx: &App) -> String {
    input.read(cx).text().to_string()
}

impl Users {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let fields = Fields {
            full_name: input(fl!("full-name"), cx),
            username: input(fl!("username"), cx),
            password: secret(fl!("password"), cx),
            confirm: secret(fl!("password-confirm"), cx),
        };
        let rename = input(fl!("full-name"), cx);
        let handle = input(fl!("username"), cx);
        let inputs = [
            &fields.full_name,
            &fields.username,
            &fields.password,
            &fields.confirm,
            &rename,
            &handle,
        ]
        .into_iter()
        .map(|field| cx.subscribe(field, |_, _, _: &TextInputEvent, cx| cx.notify()))
        .collect();
        let mut page = Self {
            runtime,
            users: Vec::new(),
            loaded: false,
            own_id: rustix::process::getuid().as_raw().into(),
            expanded: None,
            removing: None,
            form: None,
            new_admin: false,
            revealed: false,
            error: None,
            fields,
            rename,
            handle,
            _inputs: inputs,
        };
        page.reload(None, cx);
        page
    }

    /// Makes `change`, if any, then reads the accounts again.
    fn reload(&mut self, change: Option<Change>, cx: &mut Context<Self>) {
        let working = self.runtime.spawn(async move {
            let failed = match change {
                Some(change) => apply(change).await.err(),
                None => None,
            };
            (failed, load().await)
        });
        cx.spawn(async move |this, cx| {
            let Ok((failed, users)) = working.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(error) = &failed {
                    tracing::error!(error, "failed to change an account");
                }
                this.error = failed;
                match users {
                    Ok(users) => this.users = users,
                    Err(error) => this.error = Some(error.to_string()),
                }
                this.loaded = true;
                cx.notify();
            });
        })
        .detach();
    }

    /// Empties the form, passwords included, and closes it.
    fn close_form(&mut self, cx: &mut Context<Self>) {
        for field in [
            &self.fields.full_name,
            &self.fields.username,
            &self.fields.password,
            &self.fields.confirm,
        ] {
            field.update(cx, |field, cx| field.clear(cx));
        }
        self.form = None;
        self.new_admin = false;
        self.set_revealed(false, cx);
        cx.notify();
    }

    fn set_revealed(&mut self, revealed: bool, cx: &mut Context<Self>) {
        self.revealed = revealed;
        for field in [&self.fields.password, &self.fields.confirm] {
            field.update(cx, |field, cx| field.set_revealed(revealed, cx));
        }
        cx.notify();
    }

    fn open_form(&mut self, form: Form, window: &mut Window, cx: &mut Context<Self>) {
        self.close_form(cx);
        self.form = Some(form);
        let first = match form {
            Form::AddUser => &self.fields.full_name,
            Form::Password(_) => &self.fields.password,
        };
        first.focus_handle(cx).focus(window, cx);
    }

    /// The change the form asks for, or why it can't be made yet.
    fn submission(&self, form: Form, cx: &App) -> Result<Change, Option<String>> {
        let password = typed(&self.fields.password, cx);
        let confirm = typed(&self.fields.confirm, cx);
        let mismatch = !password.is_empty() && !confirm.is_empty() && password != confirm;
        match form {
            Form::Password(id) => {
                if mismatch {
                    Err(Some(fl!("password-mismatch")))
                } else if password.is_empty() || confirm.is_empty() {
                    Err(None)
                } else {
                    Ok(Change::Password(id, password))
                }
            }
            Form::AddUser => {
                let username = typed(&self.fields.username, cx);
                let full_name = typed(&self.fields.full_name, cx);
                if !username.is_empty() && !valid_username(&username) {
                    Err(Some(fl!("invalid-username")))
                } else if mismatch {
                    Err(Some(fl!("password-mismatch")))
                } else if full_name.is_empty()
                    || username.is_empty()
                    || password.is_empty()
                    || confirm.is_empty()
                {
                    Err(None)
                } else {
                    Ok(Change::Add {
                        username,
                        full_name,
                        password,
                        admin: self.new_admin,
                    })
                }
            }
        }
    }

    fn submit(&mut self, form: Form, cx: &mut Context<Self>) {
        if let Ok(change) = self.submission(form, cx) {
            self.close_form(cx);
            self.reload(Some(change), cx);
        }
    }

    fn expand(&mut self, user: &User, cx: &mut Context<Self>) {
        self.removing = None;
        if self.expanded == Some(user.id) {
            self.expanded = None;
        } else {
            self.expanded = Some(user.id);
            self.rename
                .update(cx, |field, cx| field.set_text(&user.full_name, cx));
            self.handle
                .update(cx, |field, cx| field.set_text(&user.username, cx));
        }
        cx.notify();
    }

    fn choose_picture(&mut self, id: u64, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(fl!("dialog-add").into()),
        });
        cx.spawn(async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) | Err(_) => None,
                Ok(Err(error)) => {
                    tracing::error!(%error, "failed to open the file chooser");
                    None
                }
            };
            if let Some(path) = path {
                let _ = this.update(cx, |this, cx| {
                    this.reload(Some(Change::Picture(id, path)), cx);
                });
            }
        })
        .detach();
    }

    fn form_card(&self, form: Form, cx: &mut Context<Self>) -> AnyElement {
        let submission = self.submission(form, cx);
        let ready = submission.is_ok();
        let problem = submission.err().flatten();
        let title = match form {
            Form::AddUser => fl!("add-user"),
            Form::Password(_) => fl!("change-password"),
        };
        let mut card = cosmic_gpui::form(card(cx))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(heading(title.clone()));
        if form == Form::AddUser {
            card = card
                .child(self.fields.full_name.clone())
                .child(self.fields.username.clone());
        }
        let reveal = icon_button("reveal", "view-reveal-symbolic", "👁", cx)
            .on_click(cx.listener(|this, _, _, cx| this.set_revealed(!this.revealed, cx)));
        card = card
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(self.fields.password.clone()))
                    .child(reveal),
            )
            .child(self.fields.confirm.clone());
        if form == Form::AddUser {
            card = card.child(ui::toggle(
                "new-admin",
                fl!("administrator"),
                Some(fl!("administrator", "desc")),
                self.new_admin,
                cx.listener(|this, on: &bool, _, cx| {
                    this.new_admin = *on;
                    cx.notify();
                }),
                cx,
            ));
        }
        let cancel = Button::new("cancel-form", fl!("cancel"))
            .on_click(cx.listener(|this, _, _, cx| this.close_form(cx)));
        let label = match form {
            Form::AddUser => title,
            Form::Password(_) => fl!("save"),
        };
        let confirm = Button::new("submit-form", label)
            .kind(ButtonKind::Suggested)
            .disabled(!ready)
            .on_click(cx.listener(move |this, _, _, cx| this.submit(form, cx)));
        card.children(problem.map(caption))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(cancel)
                    .child(confirm),
            )
            .into_any_element()
    }

    /// The user's name, picture and type; clicking it opens the rest.
    fn header(&self, user: &User, cx: &mut Context<Self>) -> AnyElement {
        let id = user.id;
        let kind = if user.admin {
            fl!("users", "admin")
        } else {
            fl!("users", "standard")
        };
        let picture = user
            .icon
            .clone()
            .or_else(|| Some(PathBuf::from(DEFAULT_ICON)).filter(|path| path.is_file()));
        let picture = match picture {
            Some(path) => div()
                .size(px(40.0))
                .rounded_full()
                .overflow_hidden()
                .child(img(path).size(px(40.0)).rounded_full())
                .into_any_element(),
            None => icon_button(("face", id as usize), "avatar-default-symbolic", "👤", cx)
                .into_any_element(),
        };
        let chosen = user.clone();
        let expanded = self.expanded == Some(id);
        let open = Button::new(("expand", id as usize), if expanded { "▴" } else { "▾" })
            .kind(ButtonKind::Text)
            .on_click(cx.listener(move |this, _, _, cx| this.expand(&chosen, cx)));
        div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(
                div()
                    .id(("picture", id as usize))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.choose_picture(id, cx)))
                    .child(picture),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(body(user.shown_name()))
                    .child(caption(kind).opacity(0.7)),
            )
            .child(open)
            .into_any_element()
    }

    fn details(&self, user: &User, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let id = user.id;
        let full_name = typed(&self.rename, cx);
        let username = typed(&self.handle, cx);
        let save_name = Button::new("save-name", fl!("save"))
            .disabled(full_name == user.full_name)
            .on_click(cx.listener(move |this, _, _, cx| {
                let name = typed(&this.rename, cx);
                this.reload(Some(Change::FullName(id, name)), cx);
            }));
        let save_username = Button::new("save-username", fl!("save"))
            .disabled(username == user.username || !valid_username(&username))
            .on_click(cx.listener(move |this, _, _, cx| {
                let name = typed(&this.handle, cx);
                this.reload(Some(Change::Username(id, name)), cx);
            }));
        let field = |input: &Entity<TextInput>, button: Button| {
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().w(px(260.0)).child(input.clone()))
                .child(button)
        };
        let password = Button::new("change-password", fl!("change-password")).on_click(
            cx.listener(move |this, _, window, cx| {
                this.open_form(Form::Password(id), window, cx);
            }),
        );
        let mut rows = vec![
            ui::row(fl!("full-name"), None, field(&self.rename, save_name)),
            ui::row(fl!("username"), None, field(&self.handle, save_username)),
            ui::row(fl!("password"), None, password),
        ];

        // Someone has to be left able to administer the machine.
        let last_admin = user.admin && self.users.iter().filter(|other| other.admin).count() < 2;
        if !last_admin {
            rows.push(ui::toggle(
                "admin",
                fl!("administrator"),
                Some(fl!("administrator", "desc")),
                user.admin,
                cx.listener(move |this, on: &bool, _, cx| {
                    this.reload(Some(Change::Admin(id, *on)), cx);
                }),
                cx,
            ));
        }
        if !last_admin && id != self.own_id {
            let confirming = self.removing == Some(id);
            let remove = Button::new("remove-user", fl!("remove-user"))
                .kind(ButtonKind::Destructive)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.removing == Some(id) {
                        this.removing = None;
                        this.expanded = None;
                        this.reload(Some(Change::Delete(id)), cx);
                    } else {
                        this.removing = Some(id);
                    }
                    cx.notify();
                }));
            let keep = confirming.then(|| {
                Button::new("keep-user", fl!("cancel")).on_click(cx.listener(|this, _, _, cx| {
                    this.removing = None;
                    cx.notify();
                }))
            });
            // The second press removes the account.
            let question = confirming.then(|| format!("{} {}?", fl!("remove"), user.username));
            rows.push(ui::row(
                question.unwrap_or_default(),
                None,
                div().flex().gap(px(8.0)).children(keep).child(remove),
            ));
        }
        rows
    }
}

impl Render for Users {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div().flex().flex_col().gap(px(12.0));
        if !self.loaded {
            return page;
        }
        page = page.children(self.error.clone().map(body));
        if let Some(form) = self.form {
            return page.child(self.form_card(form, cx));
        }
        for user in self.users.clone() {
            let mut rows = vec![self.header(&user, cx)];
            if self.expanded == Some(user.id) {
                rows.extend(self.details(&user, cx));
            }
            page = page.child(ui::section(None, rows, cx));
        }
        let add = Button::new("add-user", fl!("add-user"))
            .on_click(cx.listener(|this, _, window, cx| this.open_form(Form::AddUser, window, cx)));
        page.child(div().flex().justify_end().child(add))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames_are_lowercase_and_short() {
        assert!(valid_username("a-user2"));
        for name in ["", "2user", "-user", "User", "a b", "a:b", &"a".repeat(32)] {
            assert!(!valid_username(name), "{name}");
        }
    }

    #[test]
    fn login_defs_set_the_range_and_scheme() {
        let text = "# UID_MIN 1\nUID_MIN\t500\nUID_MAX 900\nENCRYPT_METHOD SHA512\n";
        assert_eq!(login_defs(text), ((500, 900), "SHA512".to_string()));
        assert_eq!(login_defs(""), ((1000, 60000), String::new()));
    }

    #[test]
    fn a_small_picture_is_used_as_it_is() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let (path, copy) = fit(file.path()).unwrap();
        assert_eq!(path, file.path());
        assert!(copy.is_none());
    }
}
