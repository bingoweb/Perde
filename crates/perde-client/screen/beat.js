// The clock of everything that moves. In front, every picture of the monitor gets its
// step. Behind other windows one shared slow beat is enough: each picture costs the
// graphics card the same, however little of it is new.
const BEAT = 1000 / 24;

/** Whether the user is working in this window. */
export const isInFront = () => document.hasFocus();

/** Run at the next step, in the background after so many beats; gives back what stops it. */
export function onBeat(run, beats = 1) {
  let frame = 0;
  if (isInFront()) {
    frame = requestAnimationFrame(run);
    return () => cancelAnimationFrame(frame);
  }
  const period = BEAT * beats;
  let wait = period - (performance.now() % period);
  // A timer may fire a moment early; that beat is this one, not the next.
  if (wait < period / 2) wait += period;
  const timer = setTimeout(() => {
    frame = requestAnimationFrame(run);
  }, wait);
  return () => {
    clearTimeout(timer);
    cancelAnimationFrame(frame);
  };
}
