//! Phosphor icons, the set the web and mobile apps use. Components' own Lucide icons
//! (chevrons, checks, close buttons) are redrawn as their Phosphor equivalents.

use gpui_kit::component::IconNamed;
use gpui_kit::{App, SharedString};

macro_rules! phosphor {
    ($($name:ident => $file:literal),* $(,)?) => {
        /// A regular-weight Phosphor icon. The bundled set, not all used yet.
        #[allow(dead_code)]
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Ph { $($name),* }

        impl Ph {
            #[cfg(test)]
            const ALL: &[Ph] = &[$(Ph::$name),*];
        }

        impl IconNamed for Ph {
            fn path(self) -> SharedString {
                match self { $(Ph::$name => concat!("icons/ph/", $file, ".svg")),* }.into()
            }
        }
    };
}

phosphor! {
    AppWindow => "app-window",
    ArrowCircleDown => "arrow-circle-down",
    ArrowClockwise => "arrow-clockwise",
    ArrowCounterClockwise => "arrow-counter-clockwise",
    ArrowLeft => "arrow-left",
    ArrowLineUp => "arrow-line-up",
    ArrowRight => "arrow-right",
    ArrowSquareOut => "arrow-square-out",
    ArrowsClockwise => "arrows-clockwise",
    Bell => "bell",
    BellRinging => "bell-ringing",
    BellSlash => "bell-slash",
    BookOpen => "book-open",
    BookmarkSimple => "bookmark-simple",
    Broadcast => "broadcast",
    CalendarBlank => "calendar-blank",
    CaretDown => "caret-down",
    CaretLeft => "caret-left",
    CaretRight => "caret-right",
    CaretUp => "caret-up",
    ChartBar => "chart-bar",
    Check => "check",
    CheckCircle => "check-circle",
    CheckSquare => "check-square",
    CircleNotch => "circle-notch",
    Clock => "clock",
    ClockCounterClockwise => "clock-counter-clockwise",
    CloudArrowDown => "cloud-arrow-down",
    Compass => "compass",
    Copy => "copy",
    CornersIn => "corners-in",
    CornersOut => "corners-out",
    Crosshair => "crosshair",
    Database => "database",
    DeviceMobile => "device-mobile",
    Devices => "devices",
    DotsSixVertical => "dots-six-vertical",
    DotsThree => "dots-three",
    DownloadSimple => "download-simple",
    Envelope => "envelope",
    Export => "export",
    Eye => "eye",
    EyeSlash => "eye-slash",
    FileText => "file-text",
    FilmSlate => "film-slate",
    Fire => "fire",
    Flag => "flag",
    FolderOpen => "folder-open",
    FolderSimple => "folder-simple",
    FolderSimplePlus => "folder-simple-plus",
    Funnel => "funnel",
    Gauge => "gauge",
    Gear => "gear",
    GithubLogo => "github-logo",
    Globe => "globe",
    HardDrive => "hard-drive",
    Headphones => "headphones",
    Heart => "heart",
    Highlighter => "highlighter",
    HourglassMedium => "hourglass-medium",
    House => "house",
    Info => "info",
    Key => "key",
    Laptop => "laptop",
    Lightning => "lightning",
    Link => "link",
    LinkSimple => "link-simple",
    List => "list",
    ListChecks => "list-checks",
    LockSimple => "lock-simple",
    MagnifyingGlass => "magnifying-glass",
    MicrophoneStage => "microphone-stage",
    Minus => "minus",
    Monitor => "monitor",
    MoonStars => "moon-stars",
    NotePencil => "note-pencil",
    Palette => "palette",
    PaperPlaneTilt => "paper-plane-tilt",
    Pause => "pause",
    PencilSimple => "pencil-simple",
    PictureInPicture => "picture-in-picture",
    Play => "play",
    Playlist => "playlist",
    Plus => "plus",
    Pulse => "pulse",
    Queue => "queue",
    Rss => "rss",
    ShareNetwork => "share-network",
    ShieldCheck => "shield-check",
    Shuffle => "shuffle",
    ShuffleAngular => "shuffle-angular",
    SidebarSimple => "sidebar-simple",
    SignOut => "sign-out",
    SkipBack => "skip-back",
    SkipForward => "skip-forward",
    SlidersHorizontal => "sliders-horizontal",
    SortAscending => "sort-ascending",
    SortDescending => "sort-descending",
    Sparkle => "sparkle",
    Moon => "moon",
    SunHorizon => "sun-horizon",
    Sun => "sun",
    SpeakerHigh => "speaker-high",
    SpeakerLow => "speaker-low",
    SpeakerX => "speaker-x",
    Square => "square",
    Stack => "stack",
    Star => "star",
    Tag => "tag",
    Timer => "timer",
    Translate => "translate",
    Trash => "trash",
    Tray => "tray",
    UploadSimple => "upload-simple",
    User => "user",
    UserCircle => "user-circle",
    UserPlus => "user-plus",
    Users => "users",
    VideoCamera => "video-camera",
    VideoCameraSlash => "video-camera-slash",
    Warning => "warning",
    WarningCircle => "warning-circle",
    Waveform => "waveform",
    WifiSlash => "wifi-slash",
    X => "x",
    XCircle => "x-circle",
}

/// The filled version of an icon, for the current page and the play button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fill(pub Ph);

impl IconNamed for Fill {
    fn path(self) -> SharedString {
        let regular = self.0.path();
        let file = regular.trim_start_matches("icons/ph/");
        format!("icons/ph/fill/{file}").into()
    }
}

/// gpui-kit's Lucide icons that have a Phosphor twin.
fn phosphor_for(lucide: &str) -> Option<&'static str> {
    let file = lucide.strip_prefix("icons/")?.strip_suffix(".svg")?;
    Some(match file {
        "check" => "icons/ph/check.svg",
        "chevron-down" => "icons/ph/caret-down.svg",
        "chevron-up" => "icons/ph/caret-up.svg",
        "chevron-left" => "icons/ph/caret-left.svg",
        "chevron-right" => "icons/ph/caret-right.svg",
        "chevrons-up-down" => "icons/ph/caret-up-down.svg",
        "close" | "window-close" => "icons/ph/x.svg",
        "search" => "icons/ph/magnifying-glass.svg",
        "eye" => "icons/ph/eye.svg",
        "eye-off" => "icons/ph/eye-slash.svg",
        "info" => "icons/ph/info.svg",
        "circle-check" => "icons/ph/check-circle.svg",
        "circle-x" => "icons/ph/x-circle.svg",
        "circle-alert" => "icons/ph/warning-circle.svg",
        "triangle-alert" => "icons/ph/warning.svg",
        "minus" | "dash" => "icons/ph/minus.svg",
        "plus" => "icons/ph/plus.svg",
        "loader" | "loader-circle" => "icons/ph/circle-notch.svg",
        "ellipsis" => "icons/ph/dots-three.svg",
        "ellipsis-vertical" => "icons/ph/dots-three-vertical.svg",
        "panel-left" | "panel-left-open" | "panel-left-close" => "icons/ph/sidebar-simple.svg",
        "settings" | "settings-2" => "icons/ph/gear.svg",
        "menu" => "icons/ph/list.svg",
        "arrow-left" => "icons/ph/arrow-left.svg",
        "arrow-right" => "icons/ph/arrow-right.svg",
        "arrow-up" => "icons/ph/arrow-up.svg",
        "arrow-down" => "icons/ph/arrow-down.svg",
        "copy" => "icons/ph/copy.svg",
        "external-link" => "icons/ph/arrow-square-out.svg",
        "play" => "icons/ph/play.svg",
        "pause" => "icons/ph/pause.svg",
        "star" => "icons/ph/star.svg",
        "star-fill" => "icons/ph/fill/star.svg",
        "heart" => "icons/ph/heart.svg",
        "inbox" => "icons/ph/tray.svg",
        "user" => "icons/ph/user.svg",
        "circle-user" => "icons/ph/user-circle.svg",
        "globe" => "icons/ph/globe.svg",
        "moon" => "icons/ph/moon.svg",
        "sun" => "icons/ph/sun.svg",
        "palette" => "icons/ph/palette.svg",
        "refresh-cw" | "rotate-cw" => "icons/ph/arrows-clockwise.svg",
        "sort-ascending" => "icons/ph/sort-ascending.svg",
        "sort-descending" => "icons/ph/sort-descending.svg",
        "folder" | "folder-closed" => "icons/ph/folder.svg",
        "folder-open" => "icons/ph/folder-open.svg",
        "file" => "icons/ph/file.svg",
        "file-text" => "icons/ph/file-text.svg",
        "calendar" => "icons/ph/calendar-blank.svg",
        "bell" => "icons/ph/bell.svg",
        "square" => "icons/ph/square.svg",
        _ => return None,
    })
}

pub fn init(cx: &mut App) {
    gpui_kit::component::set_icon_resolver(cx, |path, _| phosphor_for(path).map(Into::into));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_file_is_bundled() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/");
        let lucide = [
            "check",
            "chevron-down",
            "chevron-up",
            "chevron-left",
            "chevron-right",
            "chevrons-up-down",
            "close",
            "search",
            "eye",
            "eye-off",
            "info",
            "circle-check",
            "circle-x",
            "circle-alert",
            "triangle-alert",
            "minus",
            "plus",
            "loader",
            "ellipsis",
            "ellipsis-vertical",
            "panel-left",
            "settings",
            "menu",
            "arrow-left",
            "arrow-right",
            "arrow-up",
            "arrow-down",
            "copy",
            "external-link",
            "play",
            "pause",
            "star",
            "star-fill",
            "heart",
            "inbox",
            "user",
            "circle-user",
            "globe",
            "moon",
            "sun",
            "palette",
            "refresh-cw",
            "sort-ascending",
            "sort-descending",
            "folder",
            "folder-open",
            "file",
            "file-text",
            "calendar",
            "bell",
            "square",
        ];
        for name in lucide {
            let path = phosphor_for(&format!("icons/{name}.svg")).unwrap();
            assert!(
                std::path::Path::new(&format!("{root}{path}")).exists(),
                "{path}"
            );
        }
        for &icon in Ph::ALL {
            for path in [icon.path(), Fill(icon).path()] {
                assert!(
                    std::path::Path::new(&format!("{root}{path}")).exists(),
                    "{path}"
                );
            }
        }
    }
}
