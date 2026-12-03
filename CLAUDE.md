# DrawnRecorder: notes for agents

- Language-switch restart audit: checked 2026-12-03, not affected. A language change rebuilds only the faces (`App::faces`); the mailbox, the placer, every `cx.after` timer (all on the mailbox), the tray and the hotkey stay, and the faces hold no subscriptions.
- Texts: `i18n::tr` / `trf` with the English text as key, one JSON per language in `i18n/`; the test `every_language_has_every_text` keeps them complete. See the `drawnui-localization-rust` skill.
