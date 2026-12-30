import {day, latest, megabytes, visitorSystem} from "./releases.js";

const system = visitorSystem();
const own = system && document.getElementById(system);
if (own) {
  own.parentElement.prepend(own);
  own.parentElement.dataset.system = system;
  own.classList.add("own");
  own.querySelector("[data-own]").hidden = false;
}
// The browser went there before the order changed.
if (location.hash) document.getElementById(location.hash.slice(1))?.scrollIntoView();

for (const copy of document.querySelectorAll("[data-copy]")) {
  copy.hidden = !navigator.clipboard;
  copy.addEventListener("click", async () => {
    await navigator.clipboard.writeText(copy.previousElementSibling.textContent);
    copy.textContent = "Copied";
    setTimeout(() => copy.textContent = "Copy", 1600);
  });
}

const about = document.getElementById("about");
latest().then(release => {
  const changes = document.createElement("a");
  changes.className = "link";
  changes.href = `/changelog/#v${release.version}`;
  changes.textContent = "What changed";
  about.replaceChildren(`Version ${release.version}, from ${day(release.published)}. `, changes);
  for (const link of document.querySelectorAll("[data-file]")) {
    const file = release.files.find(file => file.name.endsWith(`-${link.dataset.file}`));
    if (file) link.querySelector("[data-size]").textContent = megabytes(file.size);
  }
}, () => {
  about.textContent = "Install it on both computers and sign in with the same account.";
});
