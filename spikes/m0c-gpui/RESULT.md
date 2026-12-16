# M0c spike result: GPUI on Windows (issue #884)

GPUI `zed-industries/gpui` rev `272c7ad7bb4aa21169708ff14cc08f085d72d1af` (crates `gpui`, `gpui_platform`). Windows 11, RTX 5080, 165 Hz.
Run: `cargo run --release -- [all|list|windows]`; `uia-dump.ps1 -Operate` dumps and pokes the UIA tree; `drive.ps1` sends real input.
`uia-result.txt` is the dump.

1. IME: `WM_IME_COMPOSITION` -> `handle_ime_composition` -> `replace_and_mark_text_in_range` / `replace_text_in_range` (gpui_platform_windows/src/window/events.rs). Real typing of CJK and emoji (SendInput Unicode) reached the InputHandler and the field held all 9 chars (surrogate pairs intact). A real composition (Microsoft IME) was not run: needs the owner.
2. UIA: button = Button[Invoke], Invoke() worked. Slider = Slider[Invoke,RangeValue] with min/max/value/small step; **RangeValue.SetValue does not work** (value stayed 50), only Increment/Decrement actions are supported. List/ListItem exposed with names, but no Selection/SelectionItem patterns. Text field = Edit[Value] (needs `aria_value`). A plain `uniform_list` exposes no nodes at all.
3. 30 windows x 5 cycles: windows 31 -> 1 each time, handles settle (629 after close vs 863 open; flat across cycles after the first).
4. DnD: UIA-free real mouse drag A1 -> List B logged `DROP`.
5. 5,000 rows, release, auto-scroll 6 rows/frame, 1195 frames: avg 6.05 ms (= 165 Hz vsync), p99 6.5 ms, max 6.7-9.9 ms, 0 frames over 16.7 ms.
