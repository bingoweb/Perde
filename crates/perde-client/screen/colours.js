// Colours that tell things apart in a list and its picture.
const COLOURS = ['#4c9dff', '#35d0c4', '#b58cff', '#ffbd5c', '#ff8fa3', '#8bd450', '#e6a06b', '#5cc8ff', '#f2e35c', '#e07be0', '#59d9a0', '#c9b79c', '#ff7a59', '#9fb4ff', '#a3d9d0', '#d98880'];
export const OTHER = '#5d7186';

/** Each key keeps its colour for as long as it is on the screen. */
export function createColours() {
  const given = new Map();
  return {
    of(key) {
      if (key === null) return OTHER;
      if (!given.has(key)) {
        const used = new Set(given.values());
        given.set(key, COLOURS.find((colour) => !used.has(colour)) ?? OTHER);
      }
      return given.get(key);
    },
    /** Forget all but these. */
    keep(keys) {
      for (const key of given.keys()) if (!keys.has(key)) given.delete(key);
    },
  };
}
