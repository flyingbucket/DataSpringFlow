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
    "query.js": "commonjs",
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

// Enough of a document for query.js: elements that hold children and text.
function queryPage({ answer, status = 200, search = "" }) {
    const listeners = new Map();
    const node = (tag = "div") => ({
        tag, children: [], dataset: {}, events: {}, hidden: false, disabled: false,
        textContent: "", value: "", className: "", href: "", selection: null,
        append(...items) { this.children.push(...items); },
        replaceChildren(...items) { this.children = items; },
        addEventListener(type, handler) { this.events[type] = handler; },
        focus() {},
        setSelectionRange(start, end) { this.selection = [start, end]; },
    });
    const head = node("thead"), body = node("tbody");
    const result = Object.assign(node(), { hidden: true, querySelector: s => s === "thead" ? head : body });
    const found = {
        "#query-text": node("textarea"), "#query-run": node("button"), "#query-status": node(),
        "#query-error": Object.assign(node(), { hidden: true }), "#query-result": result,
    };
    const requests = [];
    const location = { href: "http://localhost/query" + search, search };
    const sandbox = {
        URL, URLSearchParams, JSON, Math, location,
        localStorage: { getItem: () => null, setItem() {} },
        history: { replaceState(_, __, url) { location.href = String(url); } },
        document: {
            addEventListener: (type, handler) => listeners.set(type, handler),
            querySelector: selector => found[selector],
            createElement: node,
        },
        fetch: async (url, options) => {
            requests.push({ url, ...options });
            return { ok: status === 200, status, json: async () => answer };
        },
    };
    vm.runInNewContext(readFileSync(asset("query.js"), "utf8"), sandbox);
    listeners.get("DOMContentLoaded")();
    const settle = () => new Promise(resolve => setImmediate(resolve));
    return { found, head, body, result, requests, location, settle };
}

test("the query box sends its text and shows the rows that come back", async () => {
    const answer = {
        columns: ["id", "total_bytes", "extra.market", "owner"],
        rows: [["raw@v1", 1234567, { venue: "XNAS" }, null], ["a&b <x>@v1", 2, [1], "alice"]],
        total: 3351,
        seconds: 0.0412,
    };
    const { found, head, body, result, requests, location, settle } = queryPage({ answer });
    found["#query-text"].value = 'svc.datasets().select("id")';
    found["#query-run"].events.click();
    assert.equal(found["#query-status"].textContent, "Running…");
    await settle();

    assert.deepEqual([requests[0].url, requests[0].method, JSON.parse(requests[0].body)],
        ["/api/query", "POST", { text: 'svc.datasets().select("id")' }]);
    assert.equal(result.hidden, false);
    assert.deepEqual(head.children[0].children.map(th => [th.textContent, th.className]),
        [["id", ""], ["total_bytes", "number"], ["extra.market", ""], ["owner", ""]]);
    const [first, second] = body.children.map(tr => tr.children);
    // An ID is a link to its dataset, with the name escaped for the address.
    assert.equal(first[0].children[0].textContent, "raw@v1");
    assert.equal(second[0].children[0].href, "/workspace?id=a%26b%20%3Cx%3E%40v1");
    assert.equal(first[1].textContent, (1234567).toLocaleString());
    assert.match(first[2].children[0].textContent, /"venue": "XNAS"/);
    assert.equal(first[3].textContent, "—");
    assert.equal(found["#query-status"].textContent, `first 2 of ${(3351).toLocaleString()} rows · 0.04 s`);
    // The address carries the query, so the page can be shared.
    assert.equal(new URL(location.href).searchParams.get("q"), 'svc.datasets().select("id")');
    assert.equal(found["#query-run"].disabled, false);
});

test("a refused query shows its message and selects the place in the text", async () => {
    const answer = { message: "unknown name len", line: 2, column: 11 };
    const { found, result, settle } = queryPage({ answer, status: 400 });
    result.hidden = false;
    found["#query-text"].value = "svc.datasets()\n  .filter(len(1))";
    found["#query-text"].events.keydown({ key: "Enter", ctrlKey: true, preventDefault() {} });
    await settle();
    assert.equal(found["#query-error"].textContent, "Line 2, column 11: unknown name len");
    assert.equal(found["#query-error"].hidden, false);
    assert.deepEqual(found["#query-text"].selection, [25, 26]);
    assert.equal(found["#query-text"].value.slice(25, 28), "len");
    // The result of an earlier query does not stay under the error.
    assert.equal(result.hidden, true);

    // A refusal without a position, such as a busy server, selects nothing.
    const busy = queryPage({ answer: { message: "Another query is running.", line: null, column: null }, status: 429 });
    busy.found["#query-text"].value = "svc.datasets()";
    busy.found["#query-run"].events.click();
    await busy.settle();
    assert.equal(busy.found["#query-error"].textContent, "Another query is running.");
    assert.equal(busy.found["#query-text"].selection, null);
});

test("a query in the address runs when the page opens", async () => {
    const answer = { columns: ["n"], rows: [[1]], total: 1, seconds: 0 };
    const { found, requests, settle } = queryPage({ answer, search: "?q=svc.datasets().agg(n%3Dcount())" });
    await settle();
    assert.equal(found["#query-text"].value, "svc.datasets().agg(n=count())");
    assert.equal(requests.length, 1);
    assert.equal(found["#query-status"].textContent, "1 row · 0.00 s");
});

