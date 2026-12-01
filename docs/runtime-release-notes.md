Usage statistics price GPT 6.2 and other recent models on every device, keep price catalogs fresh, and fold only little-used models into Other.

**New**

- Device usage summaries now report per-model unpriced reasons (`noCatalog`, `unknownModel`, `partialUsage`) and catalog sync status so the Usage view can explain why a cost is incomplete.

**Changed**

- **Partial-device speed, unpriced cost explanations, and per-device split.** Model rows now show measured speed from updated devices with device/turn coverage in the tooltip instead of `—`, explain which devices reported unpriced tokens (with per-device update links and Update all) in the `≥` cost popover, and show a By device breakdown inside expanded multi-device model rows.

**Fixed**

- Devices connected through the Relay now force a fresh reference price catalog at least once a day and retry after reconnect or transient scan errors instead of staying on an outdated snapshot, and newly bundled model prices remain available even while offline or holding an older cached snapshot.
- Added verified reference prices from LiteLLM for GPT-6.2 Sol, GPT-6.2 Astra, GPT-6.1 Terra, GPT-6 Sol, GPT-6 Luna, Claude Fable 5.2, Claude Haiku 5.5, Claude Mythos 5.2, Gemini 4 Neon/Argon/Carbon/Hydrogen, and Grok 4.7 to the bundled price list so devices without a Relay snapshot still price them.
- **Charts fold into "Other" by usage, not alphabet.** Heavy models such as `gpt-6.2-astra` now always keep their own series in stacked token/cost and cache-hit charts, while lighter models fold into "Other"; the same current-view top-N rule applies to devices and threads.
- **One consistent colour per model across every view.** The model table, donut, usage map, thread chips and trend charts now share a single all-time usage-ordered colour mapping so a model keeps the same colour across windows, metrics and charts.

Update a device from Settings → Check/Update.
