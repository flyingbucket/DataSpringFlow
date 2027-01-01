// Run with node --test rust/dsf-web/tests/*.test.mjs (Node 22.7+).
//
// A script that does not parse disables every page that loads it, and no Rust
// test notices. These tests load the scripts the way a browser would.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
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
    "query-builder.js": "commonjs",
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

test("no script declares the same function twice at one level", () => {
    // A second `function name()` in one scope silently replaces the first, and
    // whatever called the first then runs the wrong code. Two declarations with
    // the same name and the same indentation are taken to share a scope.
    for (const name of ["app.js", "query.js", "query-builder.js"]) {
        const found = [...readFileSync(asset(name), "utf8").matchAll(/^( *)(?:async )?function (\w+)\(/gm)].map(m => `${m[1].length}:${m[2]}`);
        const repeated = found.filter((each, i) => found.indexOf(each) !== i);
        assert.deepEqual(repeated, [], name);
    }
});

// The smallest page app.js can run on: the elements it looks up, by selector.
function page({ suggestions = [] } = {}) {
    const listeners = new Map();
    const holder = { children: [], append(...items) { this.children.push(...items); } };
    const element = (extra = {}) => ({
        dataset: {}, hidden: false, textContent: "", value: "", title: "",
        events: {}, children: [], attributes: {},
        addEventListener(type, handler) { this.events[type] = handler; },
        setAttribute(name, value) { this.attributes[name] = String(value); },
        append(...items) { this.children.push(...items); },
        replaceChildren(...items) { this.children = items; },
        closest: () => holder,
        focus() {}, remove() {},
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
    // The totals of roots and derived datasets above the list.
    const cards = ["root", "derived"].map(kind => element({ dataset: { kind } }));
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
            querySelectorAll: selector => selector === ".metric[data-kind]" ? cards : [],
            createElement: () => element(),
        },
        setTimeout: handler => timers.push(handler),
        clearTimeout() {},
        setInterval() {},
        fetch: async url => {
            requests.push(url);
            if (url.startsWith("/api/suggest")) return { ok: true, json: async () => suggestions };
            return { ok: true, text: async () => '<a class="dataset-card"></a><button id="more" data-total="3" hidden></button>' };
        },
    };
    sandbox.window = { addEventListener() {} };
    vm.runInNewContext(readFileSync(asset("app.js"), "utf8"), sandbox);
    listeners.get("DOMContentLoaded")();
    const settle = () => new Promise(resolve => setImmediate(resolve));
    // Everything that was waiting for a pause in typing.
    const pause = () => timers.splice(0).forEach(handler => handler());
    return { found, list, cards, requests, timers, settle, pause, offers: () => holder.children[0] };
}

test("typing in the search box replaces the list and the dataset count", async () => {
    const { found, list, requests, settle, pause } = page();
    assert.equal(found[".counter"].textContent, (12345).toLocaleString());

    found["#search"].value = "venue:XNAS ";
    found["#search"].events.input();
    // The request waits for a pause in typing.
    assert.equal(requests.filter(url => url.startsWith("/ui/datasets")).length, 0);
    pause();
    await settle();

    const asked = new URL(requests.findLast(url => url.startsWith("/ui/datasets")), "http://localhost");
    assert.equal(asked.pathname, "/ui/datasets");
    assert.equal(asked.searchParams.get("q"), "venue:XNAS");
    assert.match(list.innerHTML, /dataset-card/);
    assert.equal(found[".counter"].textContent, "3");
});

test("a total above the list filters it, and pressing it again shows every type", async () => {
    const { found, cards: [root, derived], requests, settle } = page();
    const asked = () => new URL(requests.findLast(url => url.startsWith("/ui/datasets")), "http://localhost").searchParams.get("kind");

    root.onclick();
    await settle();
    assert.equal(found["#kind"].value, "root");
    assert.equal(asked(), "root");
    assert.deepEqual([root.attributes["aria-pressed"], derived.attributes["aria-pressed"]], ["true", "false"]);

    // The type menu and the totals show the same choice.
    found["#kind"].value = "derived";
    found["#kind"].events.change();
    assert.deepEqual([root.attributes["aria-pressed"], derived.attributes["aria-pressed"]], ["false", "true"]);

    derived.onclick();
    await settle();
    assert.equal(asked(), "");
    assert.equal(derived.attributes["aria-pressed"], "false");

    // Which totals are entries: roots and derived filter, dependencies open the graph.
    const overview = template("index.html");
    assert.match(overview, /<button type="button" class="metric roots" data-kind="root"/);
    assert.match(overview, /<button type="button" class="metric derived" data-kind="derived"/);
    assert.match(overview, /<a class="metric links" href="\/graph"/);
    assert.match(overview, /<article class="metric total">/);
});

test("the navigation mark comes with the page, and no page asks for it", async () => {
    const { requests, settle } = page();
    await settle();
    assert.deepEqual(requests, []);
    assert.match(template("layouts/base.html"), /id="active-count"\{% if held == 0 %\} hidden\{% endif %\}>\{% if held > 0 %\}\{\{ held \}\}/);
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
        textContent: "", value: "", className: "", href: "", title: "", selection: null,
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
        URL, URLSearchParams, JSON, Math, Date, location,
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
        columns: ["id", "total_bytes", "extra.market", "owner", "dataset.created_at"],
        rows: [["raw@v1", 1234567, { venue: "XNAS" }, null, 1767225600], ["a&b <x>@v1", 2, [1], "alice", null]],
        total: 3351,
        seconds: 0.0412,
    };
    const { found, head, body, result, requests, location, settle } = queryPage({ answer });
    found["#query-text"].value = 'svc.datasets().select("id")';
    found["#query-run"].events.click();
    assert.equal(found["#query-status"].textContent, "Running…");
    await settle();

    // A query only reads: it is a GET with the text in the address.
    assert.equal(requests[0].method, undefined);
    const asked = new URL(requests[0].url, "http://localhost");
    assert.deepEqual([asked.pathname, asked.searchParams.get("q")], ["/api/query", 'svc.datasets().select("id")']);
    assert.equal(result.hidden, false);
    assert.deepEqual(head.children[0].children.map(th => [th.textContent, th.className]),
        [["id", ""], ["total_bytes", "number"], ["extra.market", ""], ["owner", ""], ["dataset.created_at", ""]]);
    const [first, second] = body.children.map(tr => tr.children);
    // An ID is a link to its dataset, with the name escaped for the address.
    assert.equal(first[0].children[0].textContent, "raw@v1");
    assert.equal(second[0].children[0].href, "/workspace?id=a%26b%20%3Cx%3E%40v1");
    assert.equal(first[1].textContent, (1234567).toLocaleString());
    assert.match(first[2].children[0].textContent, /"venue": "XNAS"/);
    assert.equal(first[3].textContent, "—");
    // A time is shown as a date, with the stored number in its title.
    assert.equal(first[4].textContent, new Date(1767225600000).toLocaleString());
    assert.equal(first[4].title, "1767225600 (Unix seconds)");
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

test("a query too long for an address goes in a body, and a refusal of that says why", async () => {
    const text = `svc.datasets().filter(col("name").is_in([${Array.from({ length: 700 }, (_, i) => `"set${i}"`).join(", ")}]))`;
    const sent = queryPage({ answer: { columns: ["n"], rows: [[1]], total: 1, seconds: 0 } });
    sent.found["#query-text"].value = text;
    sent.found["#query-run"].events.click();
    await sent.settle();
    assert.deepEqual([sent.requests[0].url, sent.requests[0].method, JSON.parse(sent.requests[0].body)],
        ["/api/query", "POST", { text }]);
    assert.equal(sent.found["#query-status"].textContent, "1 row · 0.00 s");

    // A gateway that lets only GET through answers with a page, not with a message.
    const refused = queryPage({ answer: null, status: 405 });
    refused.found["#query-text"].value = text;
    refused.found["#query-run"].events.click();
    await refused.settle();
    assert.match(refused.found["#query-error"].textContent, /too long to send through this address .*405/);
});

test("a query in the address runs when the page opens", async () => {
    const answer = { columns: ["n"], rows: [[1]], total: 1, seconds: 0 };
    const { found, requests, settle } = queryPage({ answer, search: "?q=svc.datasets().agg(n%3Dcount())" });
    await settle();
    assert.equal(found["#query-text"].value, "svc.datasets().agg(n=count())");
    assert.equal(requests.length, 1);
    assert.equal(found["#query-status"].textContent, "1 row · 0.00 s");
});

// The condition builder writes pydsf text. Its pure part is loaded without a page.
function builder() {
    const sandbox = { JSON, String, Number, Error };
    sandbox.globalThis = sandbox;
    vm.runInNewContext(readFileSync(asset("query-builder.js"), "utf8"), sandbox);
    return sandbox.dsfBuilder;
}
// The dsf built just before these tests run, in CI and in local checks.
const cli = [
    process.env.DSF_TEST_CLI,
    process.env.CARGO_TARGET_DIR && `${process.env.CARGO_TARGET_DIR}/debug/dsf`,
    new URL("../../target/debug/dsf", import.meta.url).pathname,
].find(path => path && existsSync(path));
const parse = text => spawnSync(cli, ["collect", "--expr", text, "--plan"], { encoding: "utf8" });

test("each comparison is written as the manual writes it", () => {
    const { condition, compose } = builder();
    const row = (column, comparison, value, kind) => condition({ column, comparison, value, kind });
    assert.equal(row("extra.market.venue", "eq", "XNAS", "text"), 'col("extra.market.venue") == "XNAS"');
    assert.equal(row("owner", "ne", " alice ", "text"), 'col("owner") != "alice"');
    assert.equal(row("total_bytes", "gt", "1e6", "number"), 'col("total_bytes") > 1000000');
    assert.equal(row("file_count", "le", "-3", "number"), 'col("file_count") <= -3');
    assert.equal(row("created_at", "ge", "2026-01-05", "time"), 'col("created_at") >= date(2026, 1, 5)');
    assert.equal(row("created_at", "lt", "1767225600", "time"), 'col("created_at") < 1767225600');
    assert.equal(row("extra.ok", "eq", "TRUE", "bool"), 'col("extra.ok") == True');
    assert.equal(row("name", "starts", "raw", "text"), 'col("name").starts_with("raw")');
    assert.equal(row("extra.symbols", "has", "AAPL", "array"), 'col("extra.symbols").contains("AAPL")');
    assert.equal(row("extra.depths", "has", "10", "array"), 'col("extra.depths").contains(10)');
    assert.equal(row("tag", "in", "v1, v2 ,", "text"), 'col("tag").is_in(["v1", "v2"])');
    assert.equal(row("extra.market.book_depth", "in", "10, full, \"1\"", "mixed"), 'col("extra.market.book_depth").is_in([10, "full", "1"])');
    assert.equal(row("extra.note", "null", "", "text"), 'col("extra.note").is_null()');
    assert.equal(row("extra.note", "notnull", "ignored", "text"), '~col("extra.note").is_null()');
    // Metadata whose kind is not known: the value decides, and quotes force text.
    assert.equal(row("extra.k", "eq", "7", "mixed"), 'col("extra.k") == 7');
    assert.equal(row("extra.k", "eq", "\'7\'", "mixed"), 'col("extra.k") == "7"');
    assert.equal(row("extra.k", "eq", "false", undefined), 'col("extra.k") == False');
    assert.equal(row("tag", "eq", "7", "text"), 'col("tag") == "7"');

    for (const [column, comparison, value, kind, message] of [
        ["", "eq", "x", "text", /choose a field/],
        ["tag", "eq", "  ", "text", /a value is needed/],
        ["total_bytes", "gt", "big", "number", /big is not a number/],
        ["created_at", "ge", "yesterday", "time", /not a date/],
        ["extra.ok", "eq", "maybe", "bool", /neither true nor false/],
        ["tag", "in", " , ", "text", /a value is needed/],
        ["tag", "like", "x", "text", /choose a comparison/],
    ]) assert.throws(() => row(column, comparison, value, kind), message);

    assert.equal(compose([]), "svc.datasets()");
    assert.equal(compose(["A"], true), "svc.datasets().filter(A)");
    assert.equal(compose(["A", "B"]), "svc.datasets().filter(\n    A,\n    B,\n)");
    assert.equal(compose(["A", "B", "C"], true), "svc.datasets().filter(\n    (A)\n    | (B)\n    | (C)\n)");
});

test("what the builder writes is a query the server accepts, with the value intact", { skip: !cli && "no dsf binary built" }, () => {
    const { condition, compose } = builder();
    const awkward = ['say "hi"', "it's", "back\\slash", "tab\there", "line\nbreak", "中文 and é", "\u0008\u000c\u001f", "{% raw %}", "</script>"];
    for (const value of awkward) {
        const written = compose([condition({ column: 'extra."a.b"', comparison: "eq", value, kind: "text" })]);
        const parsed = parse(written);
        assert.equal(parsed.status, 0, `${written}\n${parsed.stderr}`);
        const [column, constant] = JSON.parse(parsed.stdout).steps[0].filter.eq;
        assert.deepEqual([column.col, constant.lit], ['extra."a.b"', value.trim()], written);
    }
    const all = compose([
        condition({ column: "extra.market.venue", comparison: "in", value: "XNAS, XNYS", kind: "text" }),
        condition({ column: "created_at", comparison: "ge", value: "2026-01-05", kind: "time" }),
        condition({ column: "extra.symbols", comparison: "has", value: "AAPL", kind: "array" }),
        condition({ column: "extra.note", comparison: "notnull", kind: "text" }),
    ]);
    assert.equal(JSON.parse(parse(all).stdout).steps[0].filter.and.length, 4, parse(all).stderr);
    const any = compose([
        condition({ column: "owner", comparison: "eq", value: "alice", kind: "text" }),
        condition({ column: "total_bytes", comparison: "gt", value: "10", kind: "number" }),
        condition({ column: "name", comparison: "starts", value: "raw", kind: "text" }),
    ], true);
    // (a | b) | c, as Python groups it.
    const filter = JSON.parse(parse(any).stdout).steps[0].filter;
    assert.deepEqual([filter.or.length, filter.or[0].or.length], [2, 2], parse(any).stderr);
});

test("suggestions are chosen with the keyboard or the mouse and complete the word being typed", async () => {
    const suggestions = [
        { text: "venue:", kind: "key", datasets: 12345 },
        { text: "nasdaq_orders@v1", kind: "dataset", datasets: null },
    ];
    const { found, requests, settle, pause, offers } = page({ suggestions });
    const box = found["#search"];
    const key = name => box.events.keydown({ key: name, preventDefault() {} });
    const type = async text => {
        box.value = text;
        box.events.input();
        pause();
        await settle();
    };
    assert.equal(offers().hidden, true);

    await type("raw ven");
    assert.equal(new URL(requests.findLast(url => url.startsWith("/api/suggest")), "http://localhost").searchParams.get("q"), "raw ven");
    assert.equal(offers().hidden, false);
    assert.deepEqual(offers().children.map(item => item.children.map(part => part.textContent)),
        [["venue:", `key · ${(12345).toLocaleString()} datasets`], ["nasdaq_orders@v1", "dataset"]]);

    // Down, down, down wraps past the end to nothing marked; up marks the last again.
    const marked = () => offers().children.map(item => item.attributes["aria-selected"]);
    key("ArrowDown");
    assert.deepEqual(marked(), ["true", "false"]);
    key("ArrowDown");
    key("ArrowDown");
    assert.deepEqual(marked(), ["false", "false"]);
    key("ArrowUp");
    assert.deepEqual(marked(), ["false", "true"]);

    // Enter replaces the word being typed, keeps the ones before, and searches.
    key("Enter");
    assert.equal(box.value, "raw nasdaq_orders@v1 ");
    assert.equal(offers().hidden, true);
    await settle();
    assert.equal(new URL(requests.findLast(url => url.startsWith("/ui/datasets")), "http://localhost").searchParams.get("q"), "raw nasdaq_orders@v1");

    // A key is completed without a space and its values are asked for at once.
    await type("ven");
    offers().children[0].events.mousedown({ preventDefault() {} });
    assert.equal(box.value, "venue:");
    await settle();
    assert.equal(new URL(requests.findLast(url => url.startsWith("/api/suggest")), "http://localhost").searchParams.get("q"), "venue:");

    // Escape closes the list and leaves Enter alone.
    await type("ven");
    let kept = false;
    box.events.keydown({ key: "Escape", preventDefault() { kept = true; } });
    assert.equal(offers().hidden, true);
    // The browser would otherwise clear a search box on Escape.
    assert.equal(kept, true);
    key("Enter");
    assert.equal(box.value, "ven");
    // An answer that arrives after the box lost focus does not reopen the list.
    box.value = "ven";
    box.events.input();
    pause();
    box.events.blur();
    await settle();
    assert.equal(offers().hidden, true);
});

