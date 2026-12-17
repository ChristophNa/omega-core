// holdInput stops the page taking input anywhere but inside allowed (the panel
// with the Cancel button), and returns a function that lets it through again. A
// video export draws its frames with the page's own renderer, so an orbit or a
// slider drag would land in the video.
const POINTER = ["pointerdown", "pointermove", "pointerup", "mousedown", "mousemove", "mouseup", "click", "dblclick",
  "contextmenu", "wheel", "touchstart", "touchmove", "touchend", "dragenter", "dragover", "drop"];
const TYPING = ["keydown", "beforeinput", "paste"];

export function holdInput(allowed) {
  const stop = (e) => {
    // The page's own clicks go through: the one on the link that saves the file.
    if (!e.isTrusted || allowed?.contains(e.target)) return;
    e.stopImmediatePropagation();
    // The browser's own shortcuts (reload, close, switch tab) still work.
    if (e.type === "keydown" && (e.metaKey || e.ctrlKey || e.altKey || /^F\d+$/.test(e.key))) return;
    if (e.cancelable) e.preventDefault();
  };
  const options = { capture: true, passive: false };
  for (const type of [...POINTER, ...TYPING]) window.addEventListener(type, stop, options);
  return () => {
    for (const type of [...POINTER, ...TYPING]) window.removeEventListener(type, stop, options);
  };
}
