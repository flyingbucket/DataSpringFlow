// Run with node --test rust/dsf-web/tests/*.test.mjs (Node 22.7+).
//
// A script that does not parse disables every page that loads it, and no Rust
// test notices. These tests load the scripts the way a browser would.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import vm from "node:vm";

const asset = name => new URL(`../assets/${name}`, import.meta.url);
const template = name => readFileSync(new URL(`../templates/${name}`, import.meta.url), "utf8");

// How each first-party script is loaded by the templates.
const scripts = {
    "app.js": "commonjs",
    "graph.js": "module",
    "graph-overlay.js": "module",
    "grouping.js": "module",
    "workspace.js": "module",
};

test("every first-party script parses", () => {
    for (const [name, type] of Object.entries(scripts)) {
        const checked = spawnSync(process.execPath, [`--input-type=${type}`, "--check"], {
            input: readFileSync(asset(name)),
            encoding: "utf8",
        });
        assert.equal(checked.status, 0, `${name}: ${checked.stderr}`);
    }
});

// The smallest page app.js can run on: the elements it looks up, by selector.
function page({ held = 0 } = {}) {
    const listeners = new Map();
    const element = (extra = {}) => ({
        dataset: {}, hidden: false, textContent: "", value: "", title: "",
        events: {},
        addEventListener(type, handler) { this.events[type] = handler; },
        setAttribute() {}, focus() {}, remove() {},
        querySelector: () => null, querySelectorAll: () => [],
        ...extra,
    });
    const more = element({ dataset: { total: "12345", next: "60" } });
    const list = element({
        html: "initial",
        querySelector: selector => selector === "#more" ? more : null,
        insertAdjacentHTML(_, html) { this.html += html; },
    });
    Object.defineProperty(list, "innerHTML", {
        get() { return this.html; },
        set(html) {
            this.html = html;
            more.dataset.total = /data-total="(\d+)"/.exec(html)[1];
        },
    });
    const found = {
        "#theme": element(), "#search": element(), "#kind": element(), "#datasets": list,
        ".counter": element(), "#empty": element(), "#reset": element(), "#active-count": element({ hidden: true }),
    };
    const requests = [];
    const timers = [];
    const sandbox = {
        URLSearchParams, Event: class {}, Number, Date,
        localStorage: { getItem: () => null, setItem() {} },
        location: { pathname: "/", search: "", reload() {} },
        document: {
            documentElement: element(), hidden: false,
            addEventListener: (type, handler) => listeners.set(type, handler),
            dispatchEvent() {},
            querySelector: selector => found[selector] ?? null,
            querySelectorAll: () => [],
        },
        setTimeout: handler => timers.push(handler),
        clearTimeout() {},
        setInterval() {},
        fetch: async url => {
            requests.push(url);
            return url === "/api/activity"
                ? { ok: true, json: async () => ({ count: held }) }
                : { ok: true, text: async () => '<a class="dataset-card"></a><button id="more" data-total="3" hidden></button>' };
        },
    };
    sandbox.window = { addEventListener() {} };
    vm.runInNewContext(readFileSync(asset("app.js"), "utf8"), sandbox);
    listeners.get("DOMContentLoaded")();
    const settle = () => new Promise(resolve => setImmediate(resolve));
    return { found, list, requests, timers, settle };
}

test("typing in the search box replaces the list and the dataset count", async () => {
    const { found, list, requests, timers, settle } = page();
    assert.equal(found[".counter"].textContent, (12345).toLocaleString());

    found["#search"].value = "venue:XNAS ";
    found["#search"].events.input();
    // The request waits for a pause in typing.
    assert.equal(requests.filter(url => url.startsWith("/ui/datasets")).length, 0);
    timers.pop()();
    await settle();

    const asked = new URL(requests.at(-1), "http://localhost");
    assert.equal(asked.pathname, "/ui/datasets");
    assert.equal(asked.searchParams.get("q"), "venue:XNAS");
    assert.match(list.innerHTML, /dataset-card/);
    assert.equal(found[".counter"].textContent, "3");
});

test("the navigation mark shows how many datasets are held, and hides at none", async () => {
    const busy = page({ held: 2 });
    await busy.settle();
    assert.equal(busy.found["#active-count"].textContent, 2);
    assert.equal(busy.found["#active-count"].hidden, false);

    const idle = page({ held: 0 });
    await idle.settle();
    assert.equal(idle.found["#active-count"].hidden, true);
});

test("the dataset count is the only .counter a list page starts with", () => {
    // app.js takes the first .counter on the page for the dataset count, so the
    // shared layout, which comes before the list, must not carry one.
    assert.doesNotMatch(template("layouts/base.html"), /class="[^"]*\bcounter\b/);
    for (const name of ["index.html", "workspace.html"]) {
        assert.equal(template(name).match(/class="[^"]*\bcounter\b/g)?.length, 1, name);
    }
});
