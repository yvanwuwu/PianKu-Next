//! Global keyboard actions and keybindings for PianKu-Next.

use gpui_kit::{App, KeyBinding};

gpui_kit::actions!(
    pianku,
    [
        FocusSearch,
        ToggleSidebar,
        ToggleDetailPanel,
        TogglePrivacyMode,
        CycleTheme,
        CloseOverlay,
        PlaySelected,
        ToggleFavoriteSelected,
        OpenTasksWindow,
        OpenOrganizeWindow,
        NavLibrary,
        NavActresses,
        NavDownloads,
        NavUploads,
        NavCloud,
        NavSettings,
        Quit,
    ]
);

pub fn register_keybindings(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-k", FocusSearch, None),
        KeyBinding::new("cmd-k", FocusSearch, None),
        KeyBinding::new("ctrl-b", ToggleSidebar, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("ctrl-\\", ToggleDetailPanel, None),
        KeyBinding::new("alt-p", TogglePrivacyMode, None),
        KeyBinding::new("ctrl-shift-t", CycleTheme, None),
        KeyBinding::new("escape", CloseOverlay, None),
        KeyBinding::new("ctrl-1", NavLibrary, None),
        KeyBinding::new("ctrl-2", NavActresses, None),
        KeyBinding::new("ctrl-3", NavDownloads, None),
        KeyBinding::new("ctrl-4", NavUploads, None),
        KeyBinding::new("ctrl-5", NavCloud, None),
        KeyBinding::new("ctrl-6", NavSettings, None),
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
}
