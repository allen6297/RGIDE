//! Which toolbar buttons accept a click.

/// Inputs that decide whether Run, Debug, Format, and Stop are active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolbarInput {
    pub compiler_ok: bool,
    pub terminal_running: bool,
    pub run_starting: bool,
    pub debugging: bool,
}

/// Enabled state for the buttons whose availability changes while a program runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolbarButtons {
    pub format: bool,
    pub run: bool,
    pub debug: bool,
    pub stop: bool,
}

impl ToolbarInput {
    /// A program is running, or a run is still being linked.
    pub fn busy(self) -> bool {
        self.terminal_running || self.run_starting || self.debugging
    }
}

/// Button availability for the current compiler and process state.
pub fn buttons(input: ToolbarInput) -> ToolbarButtons {
    let busy = input.busy();
    ToolbarButtons {
        format: input.compiler_ok,
        run: input.compiler_ok && !busy,
        debug: input.compiler_ok && !busy,
        stop: busy,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle() -> ToolbarInput {
        ToolbarInput {
            compiler_ok: true,
            terminal_running: false,
            run_starting: false,
            debugging: false,
        }
    }

    #[test]
    fn idle_enables_run_and_debug_and_disables_stop() {
        let state = buttons(idle());
        assert!(state.format && state.run && state.debug);
        assert!(!state.stop);
    }

    #[test]
    fn a_finished_run_reenables_run_and_debug() {
        // The process has exited. Leaving `terminal_running` set is what greyed
        // Debug out and left Stop red after `[exit 0]`.
        let state = buttons(ToolbarInput {
            terminal_running: false,
            ..idle()
        });
        assert!(state.run && state.debug);
        assert!(!state.stop);
    }

    #[test]
    fn a_live_run_or_debug_session_disables_run_and_debug() {
        for input in [
            ToolbarInput {
                terminal_running: true,
                ..idle()
            },
            ToolbarInput {
                run_starting: true,
                ..idle()
            },
            ToolbarInput {
                debugging: true,
                ..idle()
            },
        ] {
            let state = buttons(input);
            assert!(!state.run && !state.debug, "{input:?}");
            assert!(state.stop, "{input:?}");
        }
    }

    #[test]
    fn a_missing_compiler_disables_format_run_and_debug() {
        let state = buttons(ToolbarInput {
            compiler_ok: false,
            ..idle()
        });
        assert!(!state.format && !state.run && !state.debug);
        assert!(!state.stop);
    }
}
