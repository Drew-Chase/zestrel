// Shows every version, a few at a time while the visitor scrolls, with a list beside them that jumps to any.
import {elements} from "./markdown.js";
import {address, day, megabytes, page} from "./releases.js";

const AT_ONCE = 6;
// The API gives no more than this in one answer.
const MOST = 50;
const FILES = [
  ["windows-x86_64-setup.exe", "Windows installer"],
  ["windows-x86_64-setup.msi", "Windows .msi"],
  ["windows-x86_64-portable.zip", "Windows portable .zip"],
  ["linux-x86_64-portable.tar.gz", "Linux portable .tar.gz"],
  ["SHA256SUMS.txt", "Checksums"],
];

const list = document.getElementById("versions");
const changes = document.getElementById("changes");
const state = document.getElementById("state");
const end = document.getElementById("end");

let versions = [];
let asked = 0;
let isComplete = false;
let loading = null;
let current = null;

function make(name, className, ...content) {
  const made = document.createElement(name);
  made.className = className;
  made.append(...content);
  return made;
}

function link(href, className, ...content) {
  const made = make("a", className, ...content);
  made.href = href;
  return made;
}

/** The newest version that everyone gets. */
const newest = () => versions.find(version => !version.is_preview)?.version;

function badge({version, is_preview}) {
  if (is_preview) return [make("span", "badge", "Preview")];
  return version === newest() ? [make("span", "badge badge-newest", "Newest")] : [];
}

function showVersions() {
  list.replaceChildren(...versions.map(version => {
    const time = make("span", "block text-xs font-normal text-haze", day(version.published));
    const entry = link(`#v${version.version}`, "version", version.version, time);
    entry.addEventListener("click", event => {
      event.preventDefault();
      void go(version.version);
    });
    return make("li", "shrink-0", entry);
  }));
}

function article(release) {
  const title = make("h2", "font-display text-2xl font-extrabold sm:text-3xl",
    link(`#v${release.version}`, "hover:text-ember", release.version));
  const top = make("header", "flex flex-wrap items-center gap-x-3 gap-y-1",
    title, ...badge(release), make("time", "text-haze sm:ml-auto", day(release.published)));
  const notes = release.notes
    ? make("div", "notes mt-5", ...elements(release.notes))
    : make("p", "mt-3 text-haze", "There are no notes for this version.");
  for (const heading of notes.querySelectorAll("h3")) heading.dataset.kind = heading.textContent.trim().toLowerCase();
  const files = FILES.flatMap(([ending, name]) => {
    const file = release.files.find(file => file.name === ending || file.name.endsWith(`-${ending}`));
    if (!file) return [];
    const size = make("span", "text-haze", megabytes(file.size));
    return [make("li", "", link(address(release.version, file.name), "link", name), " ", size)];
  });
  const made = make("article", "card scroll-mt-24 p-5 sm:p-7 lg:scroll-mt-6", top, notes);
  if (files.length) {
    made.append(make("details", "mt-6 border-t border-chalk/12 pt-4",
      make("summary", "cursor-pointer font-semibold hover:text-ember", "Download this version"),
      make("ul", "mt-3 grid gap-x-6 gap-y-2 sm:grid-cols-2", ...files)));
  }
  made.id = `v${release.version}`;
  return made;
}

async function load(count) {
  state.textContent = "Loading…";
  try {
    const answer = await page(asked, Math.min(count, MOST));
    // A version that came out in the meantime moves the others along by one.
    const isChanged = answer.versions.length !== versions.length;
    versions = answer.versions;
    if (isChanged) showVersions();
    for (const release of answer.releases) {
      if (!document.getElementById(`v${release.version}`)) changes.append(article(release));
    }
    asked += answer.releases.length;
    isComplete = asked >= versions.length || answer.releases.length === 0;
    state.textContent = isComplete ? "That's where it all began." : "";
    mark();
    return true;
  } catch {
    const again = make("button", "button button-quiet ml-3", "Try again");
    again.addEventListener("click", () => void more());
    state.replaceChildren("The versions can't be loaded right now.", again);
    return false;
  }
}

/** Loads the next versions. Only once at a time, however often it's called. */
function more(count = AT_ONCE) {
  if (isComplete) return Promise.resolve(false);
  loading ??= load(count).finally(() => {
    loading = null;
    // It reports only changes, and a short answer can leave the end in view.
    watcher.unobserve(end);
    if (!state.querySelector("button")) watcher.observe(end);
  });
  return loading;
}

/** Scrolls to a version. Loads all of those before it first, and some after it, or it couldn't reach the top. */
async function go(version) {
  const place = versions.findIndex(known => known.version === version);
  if (place < 0) return;
  const needed = Math.min(place + AT_ONCE, versions.length);
  while (asked < needed) {
    if (!await more(needed - asked)) break;
  }
  const found = document.getElementById(`v${version}`);
  if (!found) return;
  history.replaceState(null, "", `#v${version}`);
  found.scrollIntoView();
  mark();
}

/** Marks the version that is being read. */
function mark() {
  const articles = [...changes.children];
  const isAtEnd = isComplete && innerHeight + scrollY >= document.documentElement.scrollHeight - 2;
  const asLinked = articles.find(article => `#${article.id}` === location.hash && isAtEnd);
  const read = asLinked ?? articles.findLast(article => article.getBoundingClientRect().top < innerHeight / 3) ?? articles[0];
  if (!read) return;
  for (const entry of list.querySelectorAll("a")) {
    const isRead = entry.hash === `#${read.id}`;
    if (isRead) entry.setAttribute("aria-current", "true");
    else entry.removeAttribute("aria-current");
    if (isRead && current !== read.id) {
      // Moves only the list, never the page.
      const [box, place] = [list.parentElement, entry.parentElement];
      box.scrollTo({
        top: place.offsetTop - box.clientHeight / 2 + place.offsetHeight / 2,
        left: place.offsetLeft - box.clientWidth / 2 + place.offsetWidth / 2,
      });
    }
  }
  current = read.id;
}

const watcher = new IntersectionObserver(entries => {
  if (entries.some(entry => entry.isIntersecting)) void more();
}, {rootMargin: "0px 0px 800px"});

let isWaiting = false;
addEventListener("scroll", () => {
  if (isWaiting) return;
  isWaiting = true;
  requestAnimationFrame(() => {
    isWaiting = false;
    mark();
  });
}, {passive: true});

const jump = () => location.hash.startsWith("#v") ? go(decodeURIComponent(location.hash.slice(2))) : undefined;
addEventListener("hashchange", () => void jump());
await more();
await jump();
