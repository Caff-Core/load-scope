//! Primary navigation routes (specs/desktop-ux.md Screens).

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Route {
    #[default]
    Overview,
    Processes,
    Ports,
    Runs,
    Settings,
}

impl Route {
    /// Sidebar order; index + 1 is the Ctrl+<n> shortcut.
    pub const ALL: [Route; 5] = [
        Route::Overview,
        Route::Processes,
        Route::Ports,
        Route::Runs,
        Route::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Route::Overview => "Overview",
            Route::Processes => "Processes",
            Route::Ports => "Ports",
            Route::Runs => "Runs",
            Route::Settings => "Settings",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Route::Overview => "ctrl-1",
            Route::Processes => "ctrl-2",
            Route::Ports => "ctrl-3",
            Route::Runs => "ctrl-4",
            Route::Settings => "ctrl-5",
        }
    }
}
