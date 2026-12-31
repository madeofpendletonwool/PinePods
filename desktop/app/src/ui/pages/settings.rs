//! Settings: a list of sections on the left, the chosen one on the right. Admins
//! also get the server's sections. Each section lives in its own file under
//! `settings/`.

mod about;
mod ai;
mod appearance;
mod backups;
mod clock;
mod connection;
mod desktop;
mod email;
mod import_export;
mod library;
mod networks;
mod notifications;
mod playback;
mod server;
pub mod sharing;
mod sign_in;
mod sponsorblock;
mod sync;
pub mod tasks;
mod users;
mod ytdlp;

use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use pinepods_core::api::Api;

use crate::i18n::t;
use crate::icons::{Fill, Ph};
use crate::session::Session;
use crate::ui::page_header;
use crate::ui::request::{load, notify_done, notify_error, send};
use crate::ui::shell::Shell;

/// Offers the podcasts in an OPML file dropped on the window.
pub fn import_opml(file: std::path::PathBuf, window: &mut Window, cx: &mut App) {
    cx.set_global(import_export::DroppedOpml(Some(file)));
    crate::ui::shell::go(crate::ui::shell::Route::Settings, window, cx);
}

/// A section of the settings, in the order listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Account,
    Appearance,
    Playback,
    Library,
    Downloads,
    Notifications,
    Desktop,
    Sharing,
    Connection,
    Sync,
    ImportExport,
    About,
    Users,
    Server,
    SignIn,
    Ai,
    Email,
    Tasks,
}

const PERSONAL: &[Section] = &[
    Section::Account,
    Section::Appearance,
    Section::Playback,
    Section::Library,
    Section::Downloads,
    Section::Notifications,
    Section::Desktop,
    Section::Sharing,
    Section::Connection,
    Section::Sync,
    Section::ImportExport,
    Section::About,
];

const ADMIN: &[Section] = &[
    Section::Users,
    Section::Server,
    Section::SignIn,
    Section::Ai,
    Section::Email,
    Section::Tasks,
];

impl Section {
    fn id(self) -> &'static str {
        match self {
            Section::Account => "account",
            Section::Appearance => "appearance",
            Section::Playback => "playback",
            Section::Library => "library",
            Section::Connection => "connection",
            Section::Sharing => "sharing",
            Section::Downloads => "downloads",
            Section::Notifications => "notifications",
            Section::Desktop => "desktop",
            Section::Sync => "sync",
            Section::ImportExport => "import-export",
            Section::About => "about",
            Section::Users => "users",
            Section::Server => "server",
            Section::SignIn => "sign-in",
            Section::Ai => "ai",
            Section::Email => "email",
            Section::Tasks => "tasks",
        }
    }

    fn from_id(id: &str) -> Option<Section> {
        PERSONAL.iter().chain(ADMIN).copied().find(|s| s.id() == id)
    }

    fn label(self) -> &'static str {
        match self {
            Section::Account => "settings.account",
            Section::Appearance => "settings.section_appearance",
            Section::Playback => "settings.playback",
            Section::Library => "settings.section_library",
            Section::Connection => "settings.section_connection",
            Section::Sharing => "settings.section_sharing",
            Section::Downloads => "downloads.settings_section",
            Section::Notifications => "settings.section_notifications",
            Section::Desktop => "settings.this_computer",
            Section::Sync => "settings.section_sync",
            Section::ImportExport => "settings.section_import_export",
            Section::About => "settings.about",
            Section::Users => "settings.section_users",
            Section::Server => "settings.section_server",
            Section::SignIn => "settings.section_sign_in",
            Section::Ai => "ai.title",
            Section::Email => "settings.section_email",
            Section::Tasks => "settings.section_tasks",
        }
    }

    fn icon(self) -> Ph {
        match self {
            Section::Account => Ph::UserCircle,
            Section::Appearance => Ph::Palette,
            Section::Playback => Ph::Play,
            Section::Library => Ph::MicrophoneStage,
            Section::Connection => Ph::Globe,
            Section::Sharing => Ph::ShareNetwork,
            Section::Downloads => Ph::DownloadSimple,
            Section::Notifications => Ph::BellRinging,
            Section::Desktop => Ph::Monitor,
            Section::Sync => Ph::ArrowsClockwise,
            Section::ImportExport => Ph::UploadSimple,
            Section::About => Ph::Info,
            Section::Users => Ph::Users,
            Section::Server => Ph::HardDrive,
            Section::SignIn => Ph::Key,
            Section::Ai => Ph::Sparkle,
            Section::Email => Ph::Envelope,
            Section::Tasks => Ph::Database,
        }
    }

    fn admin_only(self) -> bool {
        ADMIN.contains(&self)
    }
}

pub struct SettingsPage {
    section: Section,
    view: AnyView,
    is_admin: bool,
    shell: WeakEntity<Shell>,
    _task: Task<()>,
    _dropped: Subscription,
}

impl SettingsPage {
    pub fn new(shell: WeakEntity<Shell>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // `PINEPODS_DEV_SETTINGS=users` opens on a section, for screenshots.
        let dropped = cx
            .default_global::<import_export::DroppedOpml>()
            .0
            .is_some();
        let section = std::env::var("PINEPODS_DEV_SETTINGS")
            .ok()
            .and_then(|id| Section::from_id(&id))
            .unwrap_or(if dropped {
                Section::ImportExport
            } else {
                Section::Account
            });
        let _task = load(
            cx,
            {
                let api = api(cx);
                async move { api.is_admin().await }
            },
            |page: &mut Self, result, _| page.is_admin = result.unwrap_or(false),
        );
        let _dropped =
            cx.observe_global_in::<import_export::DroppedOpml>(window, |page, window, cx| {
                if cx.global::<import_export::DroppedOpml>().0.is_some() {
                    page.section = Section::ImportExport;
                    page.view = build(page.section, page.shell.clone(), window, cx);
                    cx.notify();
                }
            });
        let view = build(section, shell.clone(), window, cx);
        Self {
            section,
            view,
            is_admin: false,
            shell,
            _task,
            _dropped,
        }
    }

    fn select(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        if section == self.section {
            return;
        }
        self.section = section;
        self.view = build(section, self.shell.clone(), window, cx);
        cx.notify();
    }

    fn nav_item(&self, section: Section, cx: &mut Context<Self>) -> impl IntoElement {
        let active = section == self.section;
        let theme = cx.theme().clone();
        let icon: Icon = if active {
            Fill(section.icon()).into()
        } else {
            section.icon().into()
        };
        h_flex()
            .id(SharedString::from(format!("settings-nav-{}", section.id())))
            .gap_3()
            .px_3()
            .py_2()
            .rounded(theme.radius)
            .cursor_pointer()
            .text_sm()
            .when(active, |row| {
                row.bg(theme.muted)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.foreground)
            })
            .when(!active, |row| {
                row.text_color(theme.muted_foreground)
                    .hover(|row| row.bg(theme.list_hover).text_color(theme.foreground))
            })
            .on_click(cx.listener(move |page, _, window, cx| page.select(section, window, cx)))
            .child(icon.small().text_color(if active {
                crate::theme::accent(cx)
            } else {
                theme.muted_foreground
            }))
            .child(div().truncate().child(t(cx, section.label())))
    }
}

fn build(section: Section, shell: WeakEntity<Shell>, window: &mut Window, cx: &mut App) -> AnyView {
    match section {
        Section::Account => cx
            .new(|cx| super::settings_account::AccountSettings::new(shell, window, cx))
            .into(),
        Section::Appearance => cx.new(appearance::AppearanceSection::new).into(),
        Section::Playback => cx.new(playback::PlaybackSection::new).into(),
        Section::Library => cx.new(library::LibrarySection::new).into(),
        Section::Sharing => cx.new(sharing::SharingSection::new).into(),
        Section::Connection => cx
            .new(|cx| connection::ConnectionSection::new(window, cx))
            .into(),
        Section::Downloads => cx.new(|_| DownloadsSection).into(),
        Section::Desktop => cx.new(|_| desktop::DesktopSection::new()).into(),
        Section::Notifications => cx
            .new(|cx| notifications::NotificationsSection::new(window, cx))
            .into(),
        Section::Sync => cx.new(|cx| sync::SyncSection::new(window, cx)).into(),
        Section::ImportExport => cx
            .new(|cx| import_export::ImportExportSection::new(window, cx))
            .into(),
        Section::About => cx.new(|_| about::AboutSection).into(),
        Section::Users => cx.new(users::UsersSection::new).into(),
        Section::Server => cx.new(|cx| server::ServerSection::new(window, cx)).into(),
        Section::SignIn => cx.new(sign_in::SignInSection::new).into(),
        Section::Ai => cx.new(ai::AiSection::new).into(),
        Section::Email => cx.new(|cx| email::EmailSection::new(window, cx)).into(),
        Section::Tasks => cx.new(|cx| tasks::TasksSection::new(window, cx)).into(),
    }
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let group_title = |key: &str, cx: &App| {
            div()
                .px_3()
                .pt_4()
                .pb_1()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .child(t(cx, key).to_uppercase())
        };
        let mut nav = v_flex()
            .id("settings-nav")
            .w(px(220.))
            .flex_shrink_0()
            .h_full()
            .overflow_y_scroll()
            .pr_4()
            .border_r_1()
            .border_color(theme.border.opacity(0.6))
            .gap_0p5()
            .child(group_title("settings.group_personal", cx));
        for section in PERSONAL {
            nav = nav.child(self.nav_item(*section, cx));
        }
        if self.is_admin {
            nav = nav.child(group_title("settings.group_server", cx));
            for section in ADMIN {
                nav = nav.child(self.nav_item(*section, cx));
            }
        }
        // An admin section opened by hand for someone who isn't one shows nothing.
        let body = if self.section.admin_only() && !self.is_admin {
            div().into_any_element()
        } else {
            self.view.clone().into_any_element()
        };
        v_flex()
            .size_full()
            .px_8()
            .pt_6()
            .child(page_header(t(cx, "nav.settings"), cx))
            .child(
                h_flex().flex_1().min_h_0().items_start().child(nav).child(
                    div()
                        .id("settings-body")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_y_scroll()
                        .pl_8()
                        .pb_10()
                        .child(
                            v_flex()
                                .max_w(px(760.))
                                .child(
                                    div()
                                        .text_xl()
                                        .font_weight(FontWeight::BOLD)
                                        .pb_1()
                                        .child(t(cx, self.section.label())),
                                )
                                .child(body),
                        ),
                ),
            )
    }
}

/// The settings for downloads to this computer, shared with the Downloads page.
struct DownloadsSection;

impl Render for DownloadsSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .pt_4()
            .children(super::download_settings_rows(row, cx))
    }
}

// Shared pieces for the sections.

fn api(cx: &App) -> Api {
    cx.global::<Session>().api()
}

/// A titled group of rows within a section.
fn group(title: SharedString, cx: &App) -> Div {
    v_flex().gap_3().pt_6().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().muted_foreground)
            .child(title.to_uppercase()),
    )
}

/// A labelled row: what it is on the left, the control on the right.
fn row(
    label: SharedString,
    description: Option<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> Div {
    h_flex()
        .w_full()
        .gap_6()
        .px_4()
        .py_3()
        .rounded(cx.theme().radius_lg)
        .bg(cx.theme().muted)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().font_weight(FontWeight::MEDIUM).child(label))
                .when_some(description, |col, d| {
                    col.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(d),
                    )
                }),
        )
        .child(control)
}

/// A framed block for a form. Text fields need the page's background behind them
/// to show their edges, so this isn't the muted fill rows use.
fn form_card(cx: &App) -> Div {
    v_flex()
        .gap_3()
        .p_4()
        .rounded(cx.theme().radius_lg)
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
}

/// A muted line of text under a group, for notes and empty states.
fn note(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// A labelled text field, for forms in sections and dialogs.
fn field(label: SharedString, input: impl IntoElement, cx: &App) -> Div {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(input)
}

fn spinner(cx: &App) -> AnyElement {
    h_flex()
        .h(px(120.))
        .justify_center()
        .child(Spinner::new().color(crate::theme::accent(cx)))
        .into_any_element()
}

fn failed(message: &SharedString, cx: &App) -> AnyElement {
    div()
        .pt_4()
        .text_sm()
        .text_color(cx.theme().danger)
        .child(message.clone())
        .into_any_element()
}

/// Unix seconds as a local date and time.
fn when(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|d| {
            let local = d.with_timezone(&chrono::Local);
            format!(
                "{} {}",
                crate::ui::day(local.date_naive()),
                local.format("%H:%M")
            )
        })
        .unwrap_or_default()
}
