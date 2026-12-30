// What the website knows about the versions of the app. The API passes the files on, so nobody is sent to GitHub.
const RELEASES = `${__API__}/releases`;

/** Asks the API, and throws when it has no answer. */
async function ask(path) {
  const answer = await fetch(RELEASES + path, {signal: AbortSignal.timeout(20_000)});
  if (!answer.ok) throw new Error(`The API answered ${answer.status}`);
  return answer.json();
}

export const latest = () => ask("/latest");

/** All versions, and everything about `count` of them. */
export const page = (skip, count) => ask(`?skip=${skip}&count=${count}`);

export const address = (version, file) => `${RELEASES}/${version}/${encodeURIComponent(file)}`;

export const day = time => new Date(time).toLocaleDateString("en", {dateStyle: "long"});

export const megabytes = size => size < 100_000 ? `${Math.ceil(size / 1000)} kB` : `${(size / 1e6).toFixed(1)} MB`;

/** The visitor's system, or nothing on a phone or something unknown. */
export function visitorSystem() {
  const agent = navigator.userAgent;
  // iPads call themselves Macs, but Macs have no touch screen.
  if (/Android|iPhone|iPad|iPod|CrOS/.test(agent) || (agent.includes("Mac") && navigator.maxTouchPoints > 1)) return null;
  if (agent.includes("Windows")) return "windows";
  if (agent.includes("Mac")) return "macos";
  if (/Linux|X11/.test(agent)) return "linux";
  return null;
}
