# Equalizer Implementation Plan for Kyumus

## Primary Goal
Add a full-featured equalizer to Kyumus with vertical sliders for multiple frequency bands, draggable frequency centers per band, and preset management, integrated into the existing playback pipeline and preferences UI.

## Current State
Kyumus has a sophisticated playback engine using GStreamer's `playbin3` with custom sink bins for output routing (system, PipeWire, ALSA), ReplayGain, and pre-emphasis filtering. The DSP chain is built in `kyumus-player/src/output.rs` via `build()` which constructs a `SinkBin` with audioconvert, optional ReplayGain elements, and the output sink. No equalizer exists yet.

## Design Approach
Insert a parametric equalizer into the GStreamer pipeline between the decoder and the output sink. Use GStreamer's `equalizer-nbands` or `equalizer-10bands` element (or a chain of `equalizer-3bands`/`equalizer-5bands` if needed) controlled from the UI. Add an equalizer page to the preferences dialog with vertical sliders, draggable frequency centers, and preset management. Persist settings in the existing `Settings` struct.

---

## Phase 0: Documentation Discovery & GStreamer Equalizer Research

### How this serves the primary goal:
Identify the exact GStreamer elements available for equalization, their properties, and how to integrate them into the existing sink bin without breaking bit-perfect modes or gapless playback.

### Tasks:
1. **Research GStreamer equalizer elements** — Check `gst-inspect-1.0` for `equalizer-nbands`, `equalizer-10bands`, `equalizer-3bands`, `equalizer-5bands`, `audiofx` plugins. Document available properties (num-bands, band frequencies, gains, Q-factors).
2. **Verify GTK4 widgets for vertical sliders** — Confirm `gtk::Scale` with `Orientation::Vertical` works with `adw::ActionRow` or custom layout. Check `libadwaita` styling for vertical slider groups.
3. **Examine existing sink bin construction** — Re-read `kyumus-player/src/output.rs:65-114` to understand where to insert the equalizer in the chain.
4. **Check settings persistence** — Review `kyumus-gtk/src/playback.rs:17-43` for `Settings` struct and serialization pattern.
5. **Review preferences page pattern** — Study `kyumus-gtk/src/prefs.rs:69-247` for how pages are structured and how they connect to engine settings.

### Deliverable:
A brief "Allowed APIs" list with specific element names, property names, and GTK4 patterns to use.

---

## Phase 1: Equalizer Core in kyumus-player

### How this serves the primary goal:
Create the Rust-side equalizer configuration and pipeline integration that the UI will control.

### Tasks:
1. **Add `Equalizer` struct** in `kyumus-player/src/equalizer.rs` (new file):
   - Bands configuration: frequency (Hz), gain (dB), Q/bandwidth
   - Default 10-band ISO frequencies: 31, 62, 125, 250, 500, 1k, 2k, 4k, 8k, 16k Hz
   - Methods: `to_gstreamer_properties()` → `HashMap<String, gst::Value>` for the element
   - Presets: Flat, Bass Boost, Treble Boost, Rock, Pop, Classical, Custom
   - Serde support for persistence

2. **Modify `SinkBin` build function** in `kyumus-player/src/output.rs`:
   - Add equalizer element to chain when enabled (after ReplayGain, before audioconvert/resample)
   - Conditionally include based on `Settings.equalizer_enabled`
   - Handle bit-perfect modes: bypass equalizer entirely when `output.is_bit_perfect()`

3. **Update `Settings` struct** in `kyumus-gtk/src/playback.rs`:
   - Add `equalizer_enabled: bool`
   - Add `equalizer_bands: Vec<Band>` (or `EqualizerPreset` + custom bands)
   - Update `Default` impl

4. **Extend `Playback`** in `kyumus-gtk/src/playback.rs`:
   - `set_equalizer_enabled(bool)` → rebuild pipeline
   - `set_equalizer_bands(Vec<Band>)` → update element properties live
   - `equalizer_presets()` → return built-in presets
   - Save settings on change

### Verification:
- `cargo test -p kyumus-player` passes
- Pipeline builds with equalizer in standard mode only
- Settings persist and reload correctly

---

## Phase 2: Equalizer UI in kyumus-gtk

### How this serves the primary goal:
Build the user-facing equalizer controls in the preferences dialog with vertical sliders, draggable frequencies, and preset management.

### Tasks:
1. **Create `equalizer_ui.rs`** new module:
   - `EqualizerPage` widget using `adw::PreferencesPage`
   - Vertical slider group: 10 `gtk::Scale` (vertical) in a `gtk::Box` with horizontal layout
   - Each band: frequency label (top), vertical slider (-24 to +24 dB), frequency value (bottom)
   - Draggable frequency centers: long-press or right-click on frequency label → popover with `gtk::SpinButton` to edit Hz value
   - Preset dropdown (`adw::ComboRow`) with built-in + "Custom"
   - Enable/disable switch (`adw::SwitchRow`)
   - "Reset to Flat" button

2. **Custom widget: `VerticalSliderRow`**:
   - Composite widget: `gtk::Box` (vertical) with label, scale, value label
   - Scale: inverted (high at top), marks at 0 dB
   - CSS classes for styling: `equalizer-band`, `equalizer-band-active`
   - Tooltip shows exact frequency and gain

3. **Integrate into preferences**:
   - Add equalizer page to `prefs.rs` dialog (after Loudness group)
   - Connect to `Playback` methods
   - Live update: debounce slider changes (200ms) → call `set_equalizer_bands`

4. **Styling in `style.css`**:
   - Vertical slider styling: trough, slider, highlight at 0 dB
   - Band container spacing and alignment
   - Preset dropdown width
   - Responsive: stack vertically on narrow windows

### Verification:
- UI renders correctly in light/dark/high-contrast
- Sliders respond and update engine in real-time
- Presets apply correct band values
- Frequency editing works
- Settings persist across restarts

---

## Phase 3: Equalizer in Player Sheet (Optional Quick Access)

### How this serves the primary goal:
Provide quick access to equalizer on/off and preset switching from the now-playing sheet without opening preferences.

### Tasks:
1. **Add equalizer toggle to player sheet** in `player_ui.rs`:
   - Small button in sheet header or transport area
   - Shows current preset name or "Flat"
   - Click → popover with preset list and enable switch
   - "Open Preferences…" link at bottom

2. **Add keyboard shortcut** for toggling equalizer (e.g., `Ctrl+E`)

### Verification:
- Quick toggle works during playback
- Preset changes apply immediately
- Shortcut registered and functional

---

## Phase 4: Testing & Verification

### How this serves the primary goal:
Ensure the equalizer works correctly across all output modes, doesn't break existing features, and meets quality standards.

### Tasks:
1. **Unit tests** in `kyumus-player/tests/equalizer.rs`:
   - Band configuration serialization
   - Preset values match expectations
   - Pipeline builds with/without equalizer in each output mode
   - Gain clamping at ±24 dB

2. **Integration tests**:
   - Equalizer enabled → pipeline has element
   - Bit-perfect modes → equalizer bypassed
   - Gapless playback still works with equalizer
   - Settings persist across restarts

3. **Manual testing checklist**:
   - [ ] All 10 bands adjustable
   - [ ] Frequency centers draggable (31 Hz → 20 Hz, 16k Hz → 20k Hz)
   - [ ] Presets apply correct curves
   - [ ] Flat preset = all 0 dB
   - [ ] Bit-perfect ALSA/PipeWire: equalizer disabled, UI reflects this
   - [ ] ReplayGain + equalizer: both work together
   - [ ] Pre-emphasis + equalizer: both work together
   - [ ] Window resize: UI adapts
   - [ ] High contrast: sliders visible

### Anti-pattern guards:
- **Don't** add equalizer to bit-perfect pipeline (breaks exclusivity)
- **Don't** use `equalizer-10bands` if it forces fixed frequencies — use `equalizer-nbands` for custom centers
- **Don't** rebuild pipeline on every slider move — use live property updates
- **Don't** forget to clamp gain to element's actual range

---

## Not Now
- Per-album/track equalizer profiles (library integration)
- Auto-EQ from measurement microphone input
- Parametric EQ with variable Q per band (fixed Q for v1)
- Spectrum analyzer visualization
- MPRIS equalizer exposure