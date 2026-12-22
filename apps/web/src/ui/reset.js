// ADR-027: a slider goes back to its default on a double-click (or a double tap), as the desktop's faders and knobs do.
export const reset = (to) => (input) => {
  const back = () => {
    if (input.disabled) return;
    input.value = to;
    input.dispatchEvent(new Event('input', { bubbles: true })); // the slider's own handler does the rest
  };
  input.addEventListener('dblclick', back);
  return () => input.removeEventListener('dblclick', back);
};
