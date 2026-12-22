# Preincluded plugins

Every non-core Oh My OpenAgent capability ships as a preincluded plugin. Core capabilities (agent loop, core tools, config/model lock, slash dispatcher, sessions, goal) are compiled natively and cannot be disabled. Each plugin here has a manifest (`plugin.json`) loaded by `omo-core` at startup; users toggle them with `/plugin enable|disable <id>` or the Plugins panel in the desktop app.

See `docs/discussions/0001-omo-desktop-core-moore-automata-pi-rust-port.md` for the core / ambiguous / optional analysis that produced this split.
