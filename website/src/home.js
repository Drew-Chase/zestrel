// Offers the download for the visitor's own system. Without scripts, the button leads to all of them.
import {address, latest, visitorSystem} from "./releases.js";

const button = document.getElementById("get");
const system = visitorSystem();
if (system === "windows") {
  button.textContent = "Download for Windows";
  button.href = address("latest", "windows-x86_64-setup.exe");
} else if (system === "linux") {
  button.textContent = "Install on Linux";
  button.href = "/download/#linux";
}
if (system === "windows" || system === "linux") document.getElementById("others").hidden = false;

latest().then(release => {
  document.getElementById("newest").textContent = `Version ${release.version}, for 64-bit Windows and Linux`;
}, () => {});
