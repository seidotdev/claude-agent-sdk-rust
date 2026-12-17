// Differential oracle for `js_capture_groups` (src/alpha/schema.rs): random
// short patterns and what TS `H_` makes of them on this node: the group count
// of `new RegExp(p)` (no flags), or null when it throws. The ignored test
// `js_capture_groups_matches_node` runs it; manual use:
//   node parity/regexp_fuzz.mjs [count] [seed]  -> JSON [[pattern, groups], ...]
const ALPHABET = ["\\", "b", "B", "c", "k", "u", "x", "d", "w", "p", "n", "F", "{", "}", "[", "]",
  "(", ")", "?", "=", "<", ">", "!", ":", "*", "+", "|", "^", "$", "-", ",", ".", "0", "1", "2", "3",
  "a", "D", "😀", "𝒜", "\\u{1F600}", "\\ud83d", "\\ude00"];
const [count = 5000, seed = 1] = process.argv.slice(2).map(Number);
let state = seed >>> 0;
const random = () => { // mulberry32
  state = (state + 0x6d2b79f5) >>> 0;
  let t = Math.imul(state ^ (state >>> 15), state | 1);
  t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const groups = (p) => {
  try {
    const re = new RegExp(p);
    return new RegExp(re.source + "|").exec("").length - 1;
  } catch {
    return null;
  }
};
const seen = new Set();
const out = [];
while (out.length < count) {
  let p = "";
  for (let n = 1 + Math.floor(random() * 10); n > 0; n--) p += ALPHABET[Math.floor(random() * ALPHABET.length)];
  if (!seen.has(p)) { seen.add(p); out.push([p, groups(p)]); }
}
console.log(JSON.stringify(out));
