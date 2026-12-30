//! Every preference the settings window shows: categories, groups and rows,
//! each with its key in `settings.json`, its control and its default.
use crate::desktop::{platform::keys::keys, ui::theme::icon};

/// How a row is edited.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Control {
    Toggle,
    /// A segmented control: (saved value, label).
    Choice(&'static [(&'static str, &'static str)]),
    /// A dropdown of values shown as is.
    Select(&'static [&'static str]),
    Slider(Range),
    Stepper(Range),
    Text {
        placeholder: &'static str,
    },
    Swatches(&'static [u32]),
    Shortcut,
    /// A button that does something rather than holding a value.
    Action(&'static str),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Range {
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub unit: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Initial {
    Bool(bool),
    Num(f32),
    Text(&'static str),
    /// Actions hold nothing.
    Nothing,
}

#[derive(Debug)]
pub(crate) struct Item {
    pub key: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub control: Control,
    pub default: Initial,
}

impl Initial {
    /// The default as it is saved in `settings.json`.
    pub(crate) fn value(self) -> serde_json::Value {
        match self {
            Self::Bool(on) => on.into(),
            Self::Num(number) => number.into(),
            Self::Text(text) => text.into(),
            Self::Nothing => serde_json::Value::Null,
        }
    }
}

/// The category whose settings the core keeps.
pub(crate) const CORE: &str = "Core";

/// Something a group shows besides its rows: previews above, lists below.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Extra {
    None,
    TerminalPreview,
    ThemePicker,
    /// Theme files that did not load.
    ThemeProblems,
    LanguageTools,
    /// The core's commands to run again.
    RestoreList,
    /// Whether the core runs, and its Restart button.
    CoreService,
    /// What new sessions may use.
    SessionLimits,
    CoreBounds,
}

#[derive(Debug)]
pub(crate) struct Group {
    pub title: &'static str,
    pub hint: &'static str,
    pub extra: Extra,
    pub items: &'static [Item],
}

#[derive(Debug)]
pub(crate) struct Category {
    pub name: &'static str,
    pub blurb: &'static str,
    pub icon: &'static str,
    pub groups: &'static [Group],
}

const fn toggle(key: &'static str, label: &'static str, hint: &'static str, on: bool) -> Item {
    Item {
        key,
        label,
        hint,
        control: Control::Toggle,
        default: Initial::Bool(on),
    }
}

const fn choice(
    key: &'static str,
    label: &'static str,
    hint: &'static str,
    default: &'static str,
    options: &'static [(&'static str, &'static str)],
) -> Item {
    Item {
        key,
        label,
        hint,
        control: Control::Choice(options),
        default: Initial::Text(default),
    }
}

const fn select(
    key: &'static str,
    label: &'static str,
    hint: &'static str,
    default: &'static str,
    options: &'static [&'static str],
) -> Item {
    Item {
        key,
        label,
        hint,
        control: Control::Select(options),
        default: Initial::Text(default),
    }
}

// Keeps each catalogue row on one readable call; a struct literal would triple it.
#[allow(clippy::too_many_arguments)]
const fn slider(
    key: &'static str,
    label: &'static str,
    hint: &'static str,
    default: f32,
    min: f32,
    max: f32,
    step: f32,
    unit: &'static str,
) -> Item {
    Item {
        key,
        label,
        hint,
        control: Control::Slider(Range {
            min,
            max,
            step,
            unit,
        }),
        default: Initial::Num(default),
    }
}

// As for `slider`.
#[allow(clippy::too_many_arguments)]
const fn stepper(
    key: &'static str,
    label: &'static str,
    hint: &'static str,
    default: f32,
    min: f32,
    max: f32,
    step: f32,
    unit: &'static str,
) -> Item {
    Item {
        key,
        label,
        hint,
        control: Control::Stepper(Range {
            min,
            max,
            step,
            unit,
        }),
        default: Initial::Num(default),
    }
}

const fn text(
    key: &'static str,
    label: &'static str,
    hint: &'static str,
    default: &'static str,
    placeholder: &'static str,
) -> Item {
    Item {
        key,
        label,
        hint,
        control: Control::Text { placeholder },
        default: Initial::Text(default),
    }
}

const fn agent_args(key: &'static str, label: &'static str) -> Item {
    text(
        key,
        label,
        "Typed after the program's name, as you would in a shell.",
        "",
        "--flag value",
    )
}

const fn shortcut(key: &'static str, label: &'static str, default: &'static str) -> Item {
    Item {
        key,
        label,
        hint: "",
        control: Control::Shortcut,
        default: Initial::Text(default),
    }
}

const fn action(
    key: &'static str,
    label: &'static str,
    hint: &'static str,
    button: &'static str,
) -> Item {
    Item {
        key,
        label,
        hint,
        control: Control::Action(button),
        default: Initial::Nothing,
    }
}

const fn group(title: &'static str, hint: &'static str, items: &'static [Item]) -> Group {
    Group {
        title,
        hint,
        extra: Extra::None,
        items,
    }
}

const ON_OFF: &[(&str, &str)] = &[("on", "On"), ("off", "Off")];
const AUTO_ON_OFF: &[(&str, &str)] = &[("auto", "Auto"), ("on", "On"), ("off", "Off")];
const UI_FONTS: &[&str] = &["Geist", "Inter", "IBM Plex Sans", "Noto Sans", "System"];
const MONO_FONTS: &[&str] = &[
    "JetBrains Mono",
    "Geist Mono",
    "Fira Code",
    "IBM Plex Mono",
    "Source Code Pro",
    "Cascadia Code",
    "System monospace",
];
/// What an Editor setting says to follow the terminal's.
pub(crate) const SAME_AS_TERMINAL: &str = "Same as terminal";
const EDITOR_FONTS: &[&str] = &[
    SAME_AS_TERMINAL,
    "JetBrains Mono",
    "Geist Mono",
    "Fira Code",
    "IBM Plex Mono",
    "Source Code Pro",
    "Cascadia Code",
    "System monospace",
];
const EDITOR_SIZES: &[&str] = &[
    SAME_AS_TERMINAL,
    "11",
    "12",
    "13",
    "14",
    "15",
    "16",
    "17",
    "18",
    "20",
    "22",
    "24",
];
pub(crate) const ACCENTS: &[u32] = &[
    0xb3a4f7, 0x8fb4f2, 0x8fd9d0, 0xa6dba0, 0xf2d48f, 0xe8834f, 0xf28fad, 0xc9cce0,
];
/// What the accent setting says to use the theme's own.
pub(crate) const THEME_ACCENT: &str = "theme";
/// What the theme picker saves; it is drawn as cards, not as a row.
pub(crate) const SCHEME: Item = Item {
    key: "colors.scheme",
    label: "Theme",
    hint: "",
    control: Control::Shortcut,
    default: Initial::Text("Limora Dark"),
};
/// The theme for light mode, picked while Editing is on Light mode.
pub(crate) const SCHEME_LIGHT: Item = Item {
    key: "colors.scheme_light",
    label: "Light theme",
    hint: "",
    control: Control::Shortcut,
    default: Initial::Text("Limora Light"),
};

/// Keys the typed settings own; the window reads and writes them through those.
pub(crate) const ZOOM_KEY: &str = "appearance.zoom";
pub(crate) const TERMINAL_SIZE_KEY: &str = "terminal.font_size";

pub(crate) const CATEGORIES: &[Category] = &[
    Category {
        name: "General",
        blurb: "Startup, updates and when Limora asks before closing things.",
        icon: icon::SETTINGS,
        groups: &[
            group(
                "Startup",
                "What you see when Limora opens.",
                &[
                    choice(
                        "general.startup",
                        "On launch",
                        "Reopen where you left off, or begin clean.",
                        "restore",
                        &[
                            ("restore", "Restore spaces"),
                            ("last", "Last space"),
                            ("empty", "Empty"),
                        ],
                    ),
                    toggle(
                        "general.reconnect",
                        "Reconnect running sessions",
                        "Programs that survived the last quit are picked up again.",
                        true,
                    ),
                    text(
                        "general.default_folder",
                        "Default folder for new spaces",
                        "Where the Add space dialog starts.",
                        "~/Documents",
                        "~/",
                    ),
                ],
            ),
            group(
                "Region",
                "",
                &[choice(
                    "general.time",
                    "Time format",
                    "Session ages and agent logs.",
                    "relative",
                    &[("relative", "2h ago"), ("clock", "14:05"), ("both", "Both")],
                )],
            ),
            group(
                "Safety",
                "Ask before losing work.",
                &[
                    toggle(
                        "general.confirm_quit",
                        "Confirm before quitting",
                        "When quitting would end running sessions.",
                        true,
                    ),
                    toggle(
                        "general.confirm_close",
                        "Confirm before closing a busy pane",
                        "Only when a program other than the shell runs in it.",
                        true,
                    ),
                ],
            ),
            group(
                "Updates",
                "",
                &[
                    choice(
                        "general.channel",
                        "Update channel",
                        "Stable ships monthly, Nightly after every merge.",
                        "stable",
                        &[
                            ("stable", "Stable"),
                            ("beta", "Beta"),
                            ("nightly", "Nightly"),
                        ],
                    ),
                    toggle(
                        "general.auto_update",
                        "Check for updates automatically",
                        "",
                        true,
                    ),
                ],
            ),
        ],
    },
    Category {
        name: "Appearance",
        blurb: "Theme, interface font, zoom and density.",
        icon: icon::LOOK,
        groups: &[
            group(
                "Theme",
                "",
                &[
                    choice(
                        "appearance.theme",
                        "Color mode",
                        "System follows your desktop.",
                        "dark",
                        &[("system", "System"), ("dark", "Dark"), ("light", "Light")],
                    ),
                    Item {
                        key: "appearance.accent",
                        label: "Accent color",
                        hint: "Focus rings, selection and the active session.",
                        control: Control::Swatches(ACCENTS),
                        default: Initial::Text(THEME_ACCENT),
                    },
                ],
            ),
            group(
                "Interface font",
                "The sidebar, tabs, dialogs and this window.",
                &[
                    select(
                        "appearance.font",
                        "Font family",
                        "Any installed font works.",
                        "Geist",
                        UI_FONTS,
                    ),
                    slider(
                        "appearance.font_size",
                        "Font size",
                        "Body text; zoom scales on top of it.",
                        17.5,
                        12.,
                        22.,
                        0.5,
                        "px",
                    ),
                    slider(
                        "appearance.font_weight",
                        "Font weight",
                        "Headings stay two steps heavier.",
                        500.,
                        300.,
                        700.,
                        50.,
                        "",
                    ),
                    choice(
                        "appearance.numerals",
                        "Numerals",
                        "Tabular keeps columns of digits aligned.",
                        "proportional",
                        &[("tabular", "Tabular"), ("proportional", "Proportional")],
                    ),
                ],
            ),
            group(
                "Zoom",
                "",
                &[
                    stepper(
                        ZOOM_KEY,
                        "UI zoom",
                        keys(
                            "Scales the whole window, terminal text included. Cmd+= and Cmd+-.",
                            "Scales the whole window, terminal text included. Ctrl+= and Ctrl+-.",
                        ),
                        100.,
                        50.,
                        250.,
                        10.,
                        "%",
                    ),
                    toggle(
                        "appearance.zoom_per_display",
                        "Remember zoom per monitor",
                        "Each display keeps its own level.",
                        true,
                    ),
                ],
            ),
            group(
                "Shape & motion",
                "",
                &[
                    choice(
                        "appearance.density",
                        "Density",
                        "Row height in lists and menus.",
                        "comfortable",
                        &[
                            ("compact", "Compact"),
                            ("comfortable", "Comfortable"),
                            ("spacious", "Spacious"),
                        ],
                    ),
                    choice(
                        "appearance.radius",
                        "Corner radius",
                        "Buttons, menus, cards and fields.",
                        "default",
                        &[
                            ("sharp", "Sharp"),
                            ("default", "Default"),
                            ("round", "Round"),
                        ],
                    ),
                    choice(
                        "appearance.pane_radius",
                        "Pane corner radius",
                        "Session panes: terminals, files and editors.",
                        "default",
                        &[
                            ("sharp", "Sharp"),
                            ("default", "Default"),
                            ("round", "Round"),
                        ],
                    ),
                    choice(
                        "appearance.motion",
                        "Animations",
                        "Hover fades, springs and spinners.",
                        "auto",
                        AUTO_ON_OFF,
                    ),
                ],
            ),
        ],
    },
    Category {
        name: "Terminal",
        blurb: "Font, cursor, text rendering, scrolling and the clipboard.",
        icon: icon::TERMINAL,
        groups: &[
            Group {
                title: "Typography",
                hint: "The preview updates as you change these.",
                extra: Extra::TerminalPreview,
                items: &[
                    select(
                        "terminal.font",
                        "Font family",
                        "Nerd Font glyphs need a patched family.",
                        "JetBrains Mono",
                        MONO_FONTS,
                    ),
                    stepper(
                        TERMINAL_SIZE_KEY,
                        "Font size",
                        "Follows UI zoom unless pinned.",
                        17.,
                        8.,
                        40.,
                        1.,
                        "px",
                    ),
                    toggle(
                        "terminal.pin_size",
                        "Keep size when zooming",
                        "Zooming the interface leaves terminals alone.",
                        false,
                    ),
                    slider(
                        "terminal.font_weight",
                        "Font weight",
                        "",
                        400.,
                        100.,
                        900.,
                        50.,
                        "",
                    ),
                    slider(
                        "terminal.bold_weight",
                        "Bold weight",
                        "For bold text from programs.",
                        700.,
                        100.,
                        900.,
                        50.,
                        "",
                    ),
                    slider(
                        "terminal.line_height",
                        "Line height",
                        "Multiple of the font size.",
                        1.3,
                        1.,
                        2.,
                        0.05,
                        "×",
                    ),
                    slider(
                        "terminal.letter_spacing",
                        "Letter spacing",
                        "",
                        0.,
                        -1.,
                        3.,
                        0.25,
                        "px",
                    ),
                    choice(
                        "terminal.ligatures",
                        "Ligatures",
                        "Fonts without ligatures render as is.",
                        "on",
                        ON_OFF,
                    ),
                ],
            },
            group(
                "Cursor",
                "",
                &[
                    choice(
                        "terminal.cursor",
                        "Shape",
                        "",
                        "block",
                        &[
                            ("block", "Block"),
                            ("bar", "Bar"),
                            ("underline", "Underline"),
                        ],
                    ),
                    toggle("terminal.cursor_blink", "Blink", "", false),
                    toggle(
                        "terminal.cursor_hollow",
                        "Hollow when unfocused",
                        "Shows which pane has focus.",
                        true,
                    ),
                ],
            ),
            group(
                "Text",
                "",
                &[
                    choice(
                        "terminal.contrast",
                        "Minimum contrast",
                        "Lifts text colored too close to its background.",
                        "auto",
                        &[("auto", "Automatic"), ("off", "Off"), ("strong", "Strong")],
                    ),
                    toggle(
                        "terminal.bold_bright",
                        "Bold text uses bright colors",
                        "",
                        true,
                    ),
                    toggle(
                        "terminal.images",
                        "Inline images",
                        "Pictures programs draw with Kitty graphics or Sixel, such as yazi previews.",
                        true,
                    ),
                    text(
                        "terminal.word_separators",
                        "Word separators",
                        "Characters that end a word on double-click.",
                        " ()[]{}'\",`",
                        "",
                    ),
                    stepper(
                        "terminal.padding",
                        "Content padding",
                        "Space between a pane edge and its text.",
                        8.,
                        0.,
                        24.,
                        1.,
                        "px",
                    ),
                ],
            ),
            group(
                "Scrolling",
                "",
                &[
                    choice(
                        "terminal.scrollback",
                        "Scrollback rows",
                        "Kept in memory, about 100 bytes each. Older rows load as you scroll up.",
                        "10000",
                        &[
                            ("5000", "5k"),
                            ("10000", "10k"),
                            ("25000", "25k"),
                            ("50000", "50k"),
                        ],
                    ),
                    slider(
                        "terminal.scroll_speed",
                        "Wheel speed",
                        "Each step adds 3 rows per notch.",
                        1.,
                        1.,
                        10.,
                        1.,
                        "",
                    ),
                    slider(
                        "terminal.scroll_fast",
                        "Wheel speed with Alt",
                        "",
                        5.,
                        1.,
                        20.,
                        1.,
                        "×",
                    ),
                    toggle(
                        "terminal.smooth_scroll",
                        "Smooth scrolling",
                        "Scrollback moves by pixels instead of whole lines.",
                        true,
                    ),
                    toggle(
                        "terminal.alternate_scroll",
                        "Wheel in full-screen programs",
                        "Sends arrow keys: scrolls less and man, moves the cursor in nano.",
                        true,
                    ),
                    choice(
                        "terminal.scrollbar",
                        "Scrollbar",
                        "",
                        "auto",
                        &[
                            ("auto", "On scroll"),
                            ("always", "Always"),
                            ("never", "Hidden"),
                        ],
                    ),
                ],
            ),
            group(
                "Mouse & clipboard",
                "",
                &[
                    toggle(
                        "terminal.right_click_paste",
                        "Right-click pastes",
                        keys(
                            "Cmd+right-click opens the menu.",
                            "Ctrl+right-click opens the menu.",
                        ),
                        false,
                    ),
                    toggle(
                        "terminal.copy_on_select",
                        "Copy on select",
                        "Releasing a selection copies it. Hold Shift to select in programs that take the mouse.",
                        true,
                    ),
                    toggle(
                        "terminal.trim_gutter",
                        "Trim the left gutter on copy",
                        "",
                        true,
                    ),
                    toggle(
                        "terminal.osc52",
                        "Let programs write the clipboard",
                        "OSC 52, used by tmux, Neovim and fzf.",
                        true,
                    ),
                    toggle(
                        "terminal.mouse_capture",
                        "Let programs capture the mouse",
                        "Hold Shift to select anyway.",
                        true,
                    ),
                    toggle(
                        "terminal.focus_follows_mouse",
                        "Focus follows mouse",
                        "",
                        false,
                    ),
                    toggle(
                        "terminal.ctrl_click_links",
                        "Links and file paths",
                        keys(
                            "Cmd+click opens, a click shows actions, a middle click opens.",
                            "Ctrl+click opens, a click shows actions, a middle click opens.",
                        ),
                        true,
                    ),
                ],
            ),
            group(
                "Bell",
                "",
                &[choice(
                    "terminal.bell",
                    "Terminal bell",
                    "A bell in a pane you aren't looking at marks it, its tab and its space.",
                    "mark",
                    &[
                        ("off", "Off"),
                        ("mark", "Mark the pane"),
                        ("chime", "Mark and chime"),
                    ],
                )],
            ),
        ],
    },
    Category {
        name: "Themes",
        blurb: "The colors of the interface, the editor and terminals.",
        icon: icon::STAR,
        groups: &[
            Group {
                title: "Theme",
                hint: "Pick one for dark mode and one for light mode.",
                extra: Extra::ThemePicker,
                items: &[
                    choice(
                        "colors.editing",
                        "Editing",
                        "",
                        "dark",
                        &[("dark", "Dark mode"), ("light", "Light mode")],
                    ),
                    choice(
                        "colors.apply_to",
                        "Apply to",
                        "Terminals only keeps Limora's own colors everywhere else.",
                        "everything",
                        &[("everything", "Everything"), ("terminal", "Terminals only")],
                    ),
                ],
            },
            Group {
                title: "Your themes",
                hint: "A theme is one file. Saving it repaints Limora right away.",
                extra: Extra::ThemeProblems,
                items: &[
                    action(
                        "colors.new",
                        "New theme",
                        "Starts from the theme picked above and opens in the editor.",
                        "Create",
                    ),
                    action(
                        "colors.import",
                        "Import a theme",
                        "From VS Code, Ghostty, kitty, Alacritty, Windows Terminal, Warp or base16.",
                        "Import",
                    ),
                    action(
                        "colors.folder",
                        "Themes folder",
                        "Theme files put here show up above.",
                        "Open",
                    ),
                ],
            },
            group(
                "Overrides",
                "",
                &[
                    select(
                        "colors.background",
                        "Background",
                        "Behind terminal text.",
                        "Theme",
                        &["Theme", "Match interface"],
                    ),
                    slider(
                        "colors.opacity",
                        "Pane opacity",
                        "Below 100% the desktop shows through.",
                        100.,
                        60.,
                        100.,
                        5.,
                        "%",
                    ),
                    toggle("colors.dim_inactive", "Dim inactive panes", "", false),
                    slider("colors.dim_amount", "Dim amount", "", 20., 5., 50., 5., "%"),
                ],
            ),
        ],
    },
    Category {
        name: "Panes & layout",
        blurb: "How terminals share the window.",
        icon: icon::SPLIT_RIGHT,
        groups: &[
            group(
                "Layout",
                "",
                &[
                    choice(
                        "panes.layout",
                        "Default layout",
                        keys(
                            "Cmd+Shift+L switches a tab.",
                            "Ctrl+Shift+L switches a tab.",
                        ),
                        "tiled",
                        &[("tiled", "Tiled"), ("scrolling", "Scrolling")],
                    ),
                    stepper(
                        "panes.min_width",
                        "Minimum pane width",
                        "Splits that would go smaller are refused.",
                        320.,
                        200.,
                        600.,
                        20.,
                        "px",
                    ),
                    stepper(
                        "panes.min_height",
                        "Minimum pane height",
                        "",
                        150.,
                        100.,
                        400.,
                        10.,
                        "px",
                    ),
                    slider("panes.gap", "Gap between panes", "", 6., 0., 20., 1., "px"),
                    choice(
                        "panes.new_pane",
                        "New pane opens",
                        "",
                        "right",
                        &[
                            ("right", "Right"),
                            ("below", "Below"),
                            ("auto", "Longer side"),
                        ],
                    ),
                ],
            ),
            group(
                "Pane header",
                "",
                &[
                    choice(
                        "panes.header",
                        "Header shows",
                        "",
                        "both",
                        &[
                            ("program", "Program"),
                            ("folder", "Folder"),
                            ("both", "Both"),
                            ("hidden", "Hidden"),
                        ],
                    ),
                    toggle(
                        "panes.spinner",
                        "Shimmer the title while an agent works",
                        "",
                        true,
                    ),
                    toggle("panes.lift", "Lift panes while dragging", "", true),
                    toggle(
                        "panes.edge_split",
                        "Split by dropping on a pane edge",
                        "",
                        true,
                    ),
                ],
            ),
            group(
                "New terminals",
                "",
                &[
                    choice(
                        "panes.start_in",
                        "Start in",
                        "",
                        "space",
                        &[
                            ("space", "Space folder"),
                            ("current", "Current folder"),
                            ("home", "Home"),
                        ],
                    ),
                    choice(
                        "panes.float_start_in",
                        "Floating tabs start in",
                        "",
                        "home",
                        &[
                            ("space", "Space folder"),
                            ("current", "Current folder"),
                            ("home", "Home"),
                        ],
                    ),
                    select(
                        "panes.shell",
                        "Shell",
                        "For every new pane.",
                        "System shell",
                        &["System shell", "zsh", "bash", "fish", "nu"],
                    ),
                    text(
                        "panes.shell_args",
                        "Shell arguments",
                        "Optional, separated by spaces.",
                        "",
                        "--login",
                    ),
                    toggle(
                        "panes.close_on_exit",
                        "Close the pane when its shell exits",
                        "",
                        true,
                    ),
                ],
            ),
        ],
    },
    Category {
        name: "Sidebar & files",
        blurb: "The space list and the files panel.",
        icon: icon::SIDEBAR,
        groups: &[
            group(
                "Sidebar",
                "",
                &[
                    choice(
                        "sidebar.side",
                        "Position",
                        "",
                        "left",
                        &[("left", "Left"), ("right", "Right")],
                    ),
                    choice(
                        "sidebar.layout",
                        "Layout",
                        "Cards group each space's tabs in a card, Tree draws them as an outline, and Rail shows one space at a time beside a column of space tiles.",
                        "cards",
                        &[("cards", "Cards"), ("tree", "Tree"), ("rail", "Rail")],
                    ),
                    toggle(
                        "sidebar.git_stats",
                        "Show branch and changed lines",
                        "",
                        true,
                    ),
                    choice(
                        "sidebar.session_detail",
                        "Session subtitle",
                        "",
                        "folder",
                        &[("folder", "Folder"), ("state", "State"), ("none", "None")],
                    ),
                    toggle(
                        "sidebar.status_words",
                        "Spell out session state",
                        "Say \"detached\" on sessions with no pane, and tint ended and recovered subtitles.",
                        false,
                    ),
                    choice(
                        "sidebar.sort",
                        "Sort sessions",
                        "By activity puts agents that want you first, then working ones.",
                        "tabs",
                        &[("tabs", "Tab order"), ("activity", "Activity")],
                    ),
                    toggle(
                        "sidebar.hide_idle",
                        "Hide idle sessions",
                        "Keep working agents, ones that want you, running programs and the focused session.",
                        false,
                    ),
                    toggle(
                        "sidebar.hide_plain",
                        "Hide non-agent tabs",
                        "Show only coding agents in the sidebar, and the focused session.",
                        false,
                    ),
                    toggle(
                        "sidebar.hide_empty",
                        "Hide empty spaces",
                        "Leave out spaces with nothing running, except the one in front.",
                        false,
                    ),
                    toggle(
                        "sidebar.show_new_worktrees",
                        "Show new worktrees automatically",
                        "A worktree made outside Limora appears under its space, marked new. Off, it is added hidden.",
                        true,
                    ),
                    text(
                        "projects.folder",
                        "New projects folder",
                        "Create new project makes its folder here, and Clone from URL starts here.",
                        "~/projects",
                        "~/projects",
                    ),
                    text(
                        "worktrees.folder",
                        "New worktrees folder",
                        "A new worktree goes in this folder, under the project's name and then the branch's.",
                        "~/.limora/worktrees",
                        "~/.limora/worktrees",
                    ),
                ],
            ),
            group(
                "Files panel",
                "",
                &[
                    toggle("files.open", "Open on launch", "", true),
                    toggle(
                        "files.hidden",
                        "Show hidden files",
                        "Names starting with a dot.",
                        true,
                    ),
                    toggle("files.dim_ignored", "Dim ignored files", "", true),
                    choice(
                        "files.tab",
                        "Default tab",
                        "",
                        "files",
                        &[
                            ("files", "Files"),
                            ("changes", "Changes"),
                            ("history", "History"),
                            ("pulls", "Pull requests"),
                        ],
                    ),
                ],
            ),
        ],
    },
    Category {
        name: "Editor",
        blurb: "The built-in editor, and how files and diffs open.",
        icon: icon::CODE,
        groups: &[
            group(
                "Opening files",
                "",
                &[
                    choice(
                        "files.open_in",
                        "Open files in",
                        "Clicked in Files or in a terminal.",
                        "builtin",
                        &[
                            ("builtin", "Built-in editor"),
                            ("command", "Editor command"),
                        ],
                    ),
                    choice(
                        "files.open_as",
                        "Open files and diffs as",
                        "A split goes beside the focused pane when there is room, else in a new tab.",
                        "tab",
                        &[("tab", "New tab"), ("split", "Split")],
                    ),
                    text(
                        "files.editor",
                        "Editor command",
                        "Used when files open with a command; {file} and {line} are filled in.",
                        "$EDITOR {file}",
                        "code -g {file}:{line}",
                    ),
                ],
            ),
            group(
                "Text",
                "",
                &[
                    select(
                        "editor.font",
                        "Font family",
                        "Used by file editors and diffs.",
                        SAME_AS_TERMINAL,
                        EDITOR_FONTS,
                    ),
                    select(
                        "editor.font_size",
                        "Font size",
                        "Follows the window zoom; the line height is the terminal's.",
                        SAME_AS_TERMINAL,
                        EDITOR_SIZES,
                    ),
                    choice(
                        "editor.tab_size",
                        "Tab size",
                        "Columns a tab takes, and spaces the Tab key inserts.",
                        "4",
                        &[("2", "2"), ("4", "4"), ("8", "8")],
                    ),
                    choice(
                        "editor.indent",
                        "Indent with",
                        "What Tab and Enter insert.",
                        "spaces",
                        &[("spaces", "Spaces"), ("tabs", "Tabs")],
                    ),
                    choice(
                        "editor.blink",
                        "Blink the caret",
                        "",
                        "terminal",
                        &[
                            ("terminal", "Same as terminal"),
                            ("on", "On"),
                            ("off", "Off"),
                        ],
                    ),
                ],
            ),
            group(
                "View",
                "",
                &[
                    toggle(
                        "files.minimap",
                        "Minimap",
                        "An overview of the file beside the scrollbar.",
                        true,
                    ),
                    toggle(
                        "editor.word_wrap",
                        "Word wrap",
                        "Wrap long lines at the editor's edge. The minimap hides while lines wrap.",
                        false,
                    ),
                    toggle(
                        "editor.show_whitespace",
                        "Show whitespace",
                        "A dot in each space and an arrow across each tab.",
                        false,
                    ),
                ],
            ),
            group(
                "Saving",
                "",
                &[
                    toggle(
                        "editor.auto_save",
                        "Auto save",
                        "Save a file once you stop typing for the delay below.",
                        false,
                    ),
                    stepper(
                        "editor.auto_save_delay",
                        "Auto save delay",
                        "",
                        1000.,
                        200.,
                        10000.,
                        100.,
                        "ms",
                    ),
                    toggle(
                        "editor.format_on_save",
                        "Format on save",
                        keys(
                            "Through Oxfmt, Ruff or the file's language server; auto saves are not formatted. Cmd+Shift+I formats any time.",
                            "Through Oxfmt, Ruff or the file's language server; auto saves are not formatted. Ctrl+Shift+I formats any time.",
                        ),
                        false,
                    ),
                ],
            ),
            group(
                "Language servers",
                "",
                &[
                    toggle(
                        "editor.language_servers",
                        "Use language servers",
                        "Errors, completion, hover and formatting. One runs per language and project, starts when a file of its language opens, and stops two minutes after the last one closes.",
                        true,
                    ),
                    toggle(
                        "editor.hover",
                        "Hover info",
                        "Types, docs and problems for the word under the pointer. The card stays open while the pointer is on it.",
                        true,
                    ),
                    toggle(
                        "editor.ctrl_click",
                        keys(
                            "Cmd+click goes to definition",
                            "Ctrl+click goes to definition",
                        ),
                        "On a definition itself, it lists where the name is used. Shift+F12 lists uses anywhere.",
                        true,
                    ),
                ],
            ),
            Group {
                title: "Language tools",
                hint: "What each language uses. Yours come first; the rest download the first time a file needs them.",
                extra: Extra::LanguageTools,
                items: &[toggle(
                    "editor.download_servers",
                    "Download missing tools",
                    "Pinned versions, each checked against its SHA-256 before it runs.",
                    true,
                )],
            },
        ],
    },
    Category {
        name: "Agents",
        blurb: "Starting and recognising coding agents, and telling you when they need you.",
        icon: icon::AGENT,
        groups: &[
            group(
                "Starting agents",
                "Agents start in a new shell, typed at its first prompt, so quitting one leaves the shell. Only installed agents are listed.",
                &[
                    select(
                        "agents.default",
                        "Agent picked first",
                        "Where an agent is picked, as in the New worktree dialog.",
                        "Last used",
                        &[
                            "Last used",
                            "Claude Code",
                            "Codex",
                            "OpenCode",
                            "Gemini CLI",
                            "Cursor Agent",
                            "Copilot CLI",
                            "Amp",
                            "Droid",
                            "Qwen Code",
                            "Kimi",
                            "Crush",
                            "Goose",
                            "Aider",
                            "Hermes",
                            "Pi",
                            "omp",
                        ],
                    ),
                    agent_args("agents.args.claude", "Claude Code arguments"),
                    agent_args("agents.args.codex", "Codex arguments"),
                    agent_args("agents.args.opencode", "OpenCode arguments"),
                    agent_args("agents.args.gemini", "Gemini CLI arguments"),
                    agent_args("agents.args.cursor", "Cursor Agent arguments"),
                    agent_args("agents.args.copilot", "Copilot CLI arguments"),
                    agent_args("agents.args.amp", "Amp arguments"),
                    agent_args("agents.args.droid", "Droid arguments"),
                    agent_args("agents.args.qwen", "Qwen Code arguments"),
                    agent_args("agents.args.kimi", "Kimi arguments"),
                    agent_args("agents.args.crush", "Crush arguments"),
                    agent_args("agents.args.goose", "Goose arguments"),
                    agent_args("agents.args.aider", "Aider arguments"),
                    agent_args("agents.args.hermes", "Hermes arguments"),
                    agent_args("agents.args.pi", "Pi arguments"),
                    agent_args("agents.args.omp", "omp arguments"),
                ],
            ),
            group(
                "Detection",
                "",
                &[
                    toggle(
                        "agents.detect",
                        "Recognize coding agents",
                        "From the terminal title and the program name.",
                        true,
                    ),
                    toggle("agents.claude", "Claude Code", "", true),
                    toggle("agents.codex", "Codex", "", true),
                    toggle("agents.gemini", "Gemini CLI", "", true),
                    text(
                        "agents.extra",
                        "Other program names",
                        "Separated by commas.",
                        "",
                        "aider, opencode",
                    ),
                ],
            ),
            group(
                "Attention",
                "",
                &[
                    choice(
                        "agents.notify",
                        "Notify when an agent",
                        "",
                        "both",
                        &[
                            ("blocked", "Needs me"),
                            ("done", "Finishes"),
                            ("both", "Both"),
                            ("never", "Never"),
                        ],
                    ),
                    toggle(
                        "agents.notify_focused",
                        "Notify while Limora is focused",
                        "Also for notifications other programs send.",
                        false,
                    ),
                    toggle(
                        "agents.sound",
                        "Play a sound",
                        "One chime when an agent finishes, another when it needs you.",
                        true,
                    ),
                    slider(
                        "agents.volume",
                        "Sound volume",
                        "Also the terminal bell's chime.",
                        100.,
                        0.,
                        100.,
                        5.,
                        "%",
                    ),
                    toggle(
                        "agents.read_on_focus",
                        "Mark results read when the pane gets focus",
                        "",
                        true,
                    ),
                    toggle(
                        "agents.title_tabs",
                        "Name tabs after the agent's task",
                        "",
                        true,
                    ),
                ],
            ),
            group(
                "Permissions",
                "",
                &[toggle(
                    "agents.approve",
                    "Approve permission requests",
                    "Presses Enter when an agent asks for permission, which picks its highlighted choice (Yes in Claude Code and Codex). A tab's right-click menu turns this on or off for its session.",
                    false,
                )],
            ),
            group(
                "After a restart",
                "",
                &[toggle(
                    "agents.resume",
                    "Resume agents in their conversation",
                    "Adds a small session hook or plugin to each installed agent's settings that tells Limora which conversation a pane has open. Turning this off removes them.",
                    true,
                )],
            ),
        ],
    },
    Category {
        name: "Status bar",
        blurb: "What the bar along the bottom shows.",
        icon: icon::AUTO_APPROVE,
        groups: &[group(
            "Items",
            "",
            &[
                toggle("status.folder", "Folder", "", true),
                toggle("status.branch", "Git branch", "", true),
                toggle("status.changed", "Changed files", "", true),
                toggle(
                    "status.agents",
                    "Agents",
                    "The most urgent agent state; hover for every agent.",
                    true,
                ),
                toggle(
                    "status.usage",
                    "Agent usage meters",
                    "Five-hour and weekly limits.",
                    true,
                ),
                toggle("status.clock", "Clock", "", false),
                choice(
                    "status.size",
                    "Size",
                    "",
                    "normal",
                    &[
                        ("normal", "Normal"),
                        ("compact", "Compact"),
                        ("hidden", "Hidden"),
                    ],
                ),
            ],
        )],
    },
    Category {
        name: "Keyboard",
        blurb: "Every shortcut. Click one, then press the new keys.",
        icon: icon::KEYBOARD,
        groups: &[
            group(
                "Shortcuts",
                "",
                &[
                    shortcut("keys.new_tab", "New tab", keys("Cmd+T", "Ctrl+Shift+T")),
                    shortcut(
                        "keys.split_right",
                        "Split to the right",
                        keys("Cmd+D", "Ctrl+Shift+D"),
                    ),
                    shortcut(
                        "keys.split_down",
                        "Split below",
                        keys("Cmd+Shift+D", "Ctrl+Shift+S"),
                    ),
                    shortcut(
                        "keys.close_pane",
                        "Close the focused pane",
                        keys("Cmd+W", "Ctrl+Shift+W"),
                    ),
                    shortcut(
                        "keys.focus_previous",
                        "Focus the previous pane",
                        keys("Cmd+[", "Ctrl+Shift+["),
                    ),
                    shortcut(
                        "keys.focus_next",
                        "Focus the next pane",
                        keys("Cmd+]", "Ctrl+Shift+]"),
                    ),
                    shortcut(
                        "keys.previous_tab",
                        "Previous tab",
                        keys("Cmd+Shift+[", "Ctrl+Shift+Tab"),
                    ),
                    shortcut(
                        "keys.layout",
                        "Tiled or scrolling layout",
                        keys("Cmd+Shift+L", "Ctrl+Shift+L"),
                    ),
                    shortcut(
                        "keys.sidebar",
                        "Show or hide the sidebar",
                        keys("Cmd+B", "Ctrl+Shift+B"),
                    ),
                    shortcut(
                        "keys.files",
                        "Show or hide the files panel",
                        keys("Cmd+Shift+E", "Ctrl+Shift+E"),
                    ),
                    shortcut(
                        "keys.find",
                        "Find in the terminal",
                        keys("Cmd+F", "Ctrl+Shift+F"),
                    ),
                    shortcut("keys.zoom_in", "Zoom in", keys("Cmd+=", "Ctrl+=")),
                    shortcut("keys.zoom_out", "Zoom out", keys("Cmd+-", "Ctrl+-")),
                    shortcut("keys.zoom_reset", "Reset zoom", keys("Cmd+0", "Ctrl+0")),
                    shortcut(
                        "keys.terminal_zoom_in",
                        "Bigger terminal text",
                        keys("Cmd+Shift+=", "Ctrl+Shift+="),
                    ),
                    shortcut(
                        "keys.terminal_zoom_out",
                        "Smaller terminal text",
                        keys("Cmd+Shift+-", "Ctrl+Shift+-"),
                    ),
                    shortcut(
                        "keys.terminal_zoom_reset",
                        "Default terminal text size",
                        keys("Cmd+Shift+0", "Ctrl+Shift+0"),
                    ),
                    shortcut("keys.settings", "Open settings", keys("Cmd+,", "Ctrl+,")),
                ],
            ),
            group(
                "Behavior",
                "",
                &[toggle(
                    "keys.alt_escape",
                    keys(
                        "Option sends an Escape prefix",
                        "Alt sends an Escape prefix",
                    ),
                    "",
                    true,
                )],
            ),
        ],
    },
    Category {
        name: "Advanced",
        blurb: "Files, data and things that rarely need changing.",
        icon: icon::FILTER,
        groups: &[
            group(
                "Configuration",
                "",
                &[
                    action(
                        "advanced.open_file",
                        "settings.json",
                        "Every setting as text.",
                        "Open",
                    ),
                    action(
                        "advanced.reveal",
                        "Config folder",
                        "~/.config/limora",
                        "Reveal",
                    ),
                    action(
                        "advanced.reset_all",
                        "Reset all settings",
                        "Back to every default.",
                        "Reset",
                    ),
                ],
            ),
            group(
                "Sessions",
                "",
                &[
                    toggle(
                        "advanced.keep_sessions",
                        "Keep sessions alive after quitting",
                        "The background service holds them.",
                        true,
                    ),
                    select(
                        "advanced.log_level",
                        "Log level",
                        "",
                        "Warn",
                        &["Error", "Warn", "Info", "Debug"],
                    ),
                ],
            ),
            group(
                "Data",
                "",
                &[action(
                    "advanced.clear_cache",
                    "Cached data",
                    "Icons, git status and the file index.",
                    "Clear",
                )],
            ),
        ],
    },
    Category {
        name: CORE,
        blurb: "lc, the background service that keeps your sessions.",
        icon: icon::CORE,
        groups: &[
            Group {
                title: "Service",
                hint: "",
                extra: Extra::CoreService,
                items: &[],
            },
            Group {
                title: "Session limits",
                hint: "What all programs of one session may use together. New sessions start with this; lc limit gives a running one its own.",
                extra: Extra::SessionLimits,
                items: &[],
            },
            Group {
                title: "Commands to restore",
                hint: "Run again in their pane after a reboot or a crash. A * stands for any arguments. Also edited with lc restore.",
                extra: Extra::RestoreList,
                items: &[],
            },
            Group {
                title: "Core limits",
                hint: "Kept in core.json. They count once the core restarts and the window opens again.",
                extra: Extra::CoreBounds,
                items: &[],
            },
        ],
    },
    Category {
        name: "About",
        blurb: "Version and licenses.",
        icon: icon::HELP,
        groups: &[group(
            "Limora",
            "",
            &[
                action(
                    "about.version",
                    concat!("Version ", env!("CARGO_PKG_VERSION")),
                    "GPUI on Wayland.",
                    "Check for updates",
                ),
                action("about.licenses", "Licenses", "Open-source notices.", "View"),
            ],
        )],
    },
];

pub(crate) const JSON_ONLY: &[Item] = &[
    stepper(
        "editor.hover_delay",
        "Hover delay",
        "How long the pointer rests on a word before its hover info shows.",
        300.,
        0.,
        2000.,
        50.,
        "ms",
    ),
    choice(
        "editor.formatter",
        "Formatter",
        "Oxfmt for web files and Ruff for Python, or the language server for every file.",
        "auto",
        &[("auto", "Oxfmt and Ruff"), ("server", "Language server")],
    ),
];

fn every_item() -> impl Iterator<Item = &'static Item> {
    CATEGORIES
        .iter()
        .flat_map(|category| category.groups)
        .flat_map(|group| group.items)
        .chain(JSON_ONLY)
}

/// The row with this key.
pub(crate) fn item(key: &str) -> Option<&'static Item> {
    every_item().find(|item| item.key == key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_key_is_unique_and_namespaced() {
        let mut seen = HashSet::new();
        for item in every_item() {
            assert!(
                item.key.contains('.'),
                "{} has no category prefix",
                item.key
            );
            assert!(seen.insert(item.key), "{} appears twice", item.key);
        }
    }

    #[test]
    fn defaults_fit_their_controls() {
        for item in every_item() {
            match (item.control, item.default) {
                (Control::Toggle, Initial::Bool(_)) => {}
                (Control::Choice(options), Initial::Text(value)) => {
                    assert!(
                        options.iter().any(|(saved, _)| *saved == value),
                        "{}",
                        item.key
                    );
                }
                (Control::Select(options), Initial::Text(value)) => {
                    assert!(options.contains(&value), "{}", item.key);
                }
                (Control::Slider(range) | Control::Stepper(range), Initial::Num(value)) => {
                    assert!((range.min..=range.max).contains(&value), "{}", item.key);
                }
                (Control::Text { .. } | Control::Shortcut, Initial::Text(_)) => {}
                (Control::Swatches(_), Initial::Text(value)) => {
                    assert_eq!(value, THEME_ACCENT, "{}", item.key);
                }
                (Control::Action(_), Initial::Nothing) => {}
                _ => panic!("{} has a default its control cannot show", item.key),
            }
        }
    }
}
