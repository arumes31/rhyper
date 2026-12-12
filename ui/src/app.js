const { invoke } = window.__TAURI__.core;
const list = document.getElementById("vms");
const error = document.getElementById("error");

function card(vm) {
  const li = document.createElement("li");
  li.className = "card";
  const h = document.createElement("h2");
  h.textContent = vm.name; // textContent: names come from the system, never render as HTML
  const meta = document.createElement("div");
  meta.className = "meta";
  for (const [text, cls] of [[vm.running ? "Running" : "Stopped", "state" + (vm.running ? " on" : "")], [vm.kind.toUpperCase(), "tag"], ...(vm.protected ? [["Protected", "tag"]] : [])]) {
    const s = document.createElement("span");
    s.className = cls;
    s.textContent = text;
    meta.append(s);
  }
  li.append(h, meta);
  return li;
}

async function refresh() {
  error.hidden = true;
  try {
    const vms = await invoke("list_vms");
    list.replaceChildren(...vms.map(card));
    if (!vms.length) list.innerHTML = '<li class="empty">No machines yet.</li>';
  } catch (e) {
    error.textContent = String(e);
    error.hidden = false;
  }
}

document.getElementById("refresh").addEventListener("click", refresh);
refresh();
setInterval(refresh, 5000);
