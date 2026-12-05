//! Primary navigation routes (specs/desktop-ux.md Screens).

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Route {
    #[default]
    Overview,
    Processes,
    Ports,
    Settings,
}

impl Route {
    /// Sidebar order; index + 1 is the Ctrl+<n> shortcut.
    pub const ALL: [Route; 4] = [
        Route::Overview,
        Route::Processes,
        Route::Ports,
        Route::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Route::Overview => "Overview",
            Route::Processes => "Processes",
            Route::Ports => "Ports",
            Route::Settings => "Settings",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Route::Overview => "ctrl-1",
            Route::Processes => "ctrl-2",
            Route::Ports => "ctrl-3",
            Route::Settings => "ctrl-4",
        }
    }
}
