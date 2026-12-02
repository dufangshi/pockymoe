Vision models receive images (with a per-model switch and a notice before sending), and opening a thread shows its current content within a second.

**New**

- **Per-model image support in Settings → Upstreams.** Model input modalities (`supports_vision`, audio and PDF) now flow from the Relay and bundled model catalog into discovered upstream models, and owners can mark or unmark any model as **Accepts images** when editing or applying a connection.
- **Pre-send composer warning for non-vision models.** Attaching a photo while the thread's model does not read images marks the photo chip (`Not sent`) and displays a notice above the prompt explaining how to switch models or enable image input in Settings → Upstreams; the warning clears as soon as a vision model is selected.

**Changed**

- Long running turns now send only the latest steps up front in the summary and initial turn detail (`Show N earlier steps` loads the full turn on demand), cutting initial relay payload sizes by over 80% on active multi-hundred-step turns.

**Fixed**

- DeepSeek Harness threads using multimodal models whose upstream `/models` endpoint omits `input_modalities` (including `deepseek-v4-1-flash-1017`), Anthropic-format DSH routes (`llm-deepseek`), default-route `web` profile sessions, and mid-thread switches from text-only to vision models now deliver attached photos inline instead of downgrading them to file links.
- Switching to a thread over the Relay no longer stays stuck on stale cached output for 10+ seconds. Detail reads and harness auto-resume now run in parallel, slow mutations or resumes on one thread no longer block reads on another route, silent refreshes coalesce single-flight instead of discarding in-flight reads during live event bursts, and slower or older responses never overwrite newer thread state.
- Cached threads shown while refreshing now display a **Refreshing…** indicator and hold back the "N min without new output" quiet label until fresh data or live events arrive, rather than computing elapsed quiet time from stale cache.

Update a device from Settings → Check/Update.
