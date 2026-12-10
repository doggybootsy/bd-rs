// bd_ui .svelte files: IntelliSense by forwarding to rust-analyzer.
//
// `bd ide-gen` turns a .svelte file (unsaved text included) into a shadow
// Rust file that holds every piece of its Rust verbatim, plus an offset map.
// The shadow file is part of the crate under `#[cfg(rust_analyzer)]`, so
// rust-analyzer analyzes it. Requests at a position in the .svelte are
// forwarded to the same text in the shadow file and the results mapped back;
// rust-analyzer's diagnostics on the shadow file are shown on the .svelte.
//
// Saving a .svelte also re-runs rust-analyzer's check (`bd check`), so build
// errors appear too.
const vscode = require("vscode");
const cp = require("child_process");
const path = require("path");
const fs = require("fs");

/** svelte fsPath -> { version, shadow, map, code } */
const shadows = new Map();
/** svelte fsPath -> { version, promise } */
const pending = new Map();
/** shadow fsPath -> svelte Uri */
const bySha = new Map();
let diagnostics;
/** Markup syntax errors (`bd ide-gen` couldn't parse the file), per .svelte. */
let syntaxDiagnostics;
/** `<style>` problems: what bd_css drops, and properties bd_ui doesn't know. */
let cssDiagnostics;
/** .svelte fsPaths with a syntax error now: their rust-analyzer ones are stale. */
const broken = new Set();
/** "bd-svelte" in the Output panel (and the extension host's log folder). */
let log = { info() {}, warn() {} };

function bdBinary(doc) {
	const configured = vscode.workspace.getConfiguration("bdSvelte").get("bd");
	if (configured) return configured;
	const ws = vscode.workspace.getWorkspaceFolder(doc.uri);
	return ws ? path.join(ws.uri.fsPath, "target", "debug", "bd") : "bd";
}

/** The shadow for this exact version of `doc` (regenerated if needed). */
function regen(doc) {
	const key = doc.uri.fsPath;
	const version = doc.version;
	const cur = shadows.get(key);
	if (cur && cur.version === version) return Promise.resolve(cur);
	const p = pending.get(key);
	if (p && p.version === version) return p.promise;
	const promise = new Promise((resolve) => {
		const child = cp.execFile(bdBinary(doc), ["ide-gen", "--stdin", "--no-write", key], { maxBuffer: 64 << 20 }, (err, stdout) => {
			let r;
			try {
				r = JSON.parse(stdout);
			} catch {
				log.warn(`bd ide-gen failed for ${key}: ${err ? err.message : "unreadable output"}`);
				return resolve(cur); // bd missing or failed: keep the last good one
			}
			showCssProblems(doc, r.css || []);
			if (r.error || !r.map) {
				log.info(`bd ide-gen: ${r.error || "no map"} (${key})`);
				showSyntaxError(doc, r.error);
				return resolve(cur); // syntax error mid-edit
			}
			clearSyntaxError(doc);
			r.version = version;
			shadows.set(key, r);
			writeMap(key, r);
			bySha.set(r.shadow, doc.uri);
			resolve(r);
		});
		child.stdin.end(doc.getText());
	});
	pending.set(key, { version, promise });
	return promise;
}

/** Elements with no closing tag (the compiler's `VOID`). */
const VOID_TAGS = new Set(["input", "img"]);

/**
 * The text before `offset` is inside `<script>`/`<style>`, or inside an
 * unclosed `{` (an expression or block tag): no markup there.
 */
function inCodeAt(text, offset) {
	const before = text.slice(0, offset);
	const lastOpen = (tag) => before.lastIndexOf(`<${tag}`);
	for (const tag of ["script", "style"]) {
		const o = lastOpen(tag);
		if (o >= 0 && before.indexOf(`</${tag}>`, o) < 0) return true;
	}
	let depth = 0;
	let quote = null;
	for (let i = 0; i < before.length; i++) {
		const c = before[i];
		if (quote) {
			if (c === quote && before[i - 1] !== "\\") quote = null;
		} else if (depth > 0 && (c === '"' || c === "'")) {
			quote = c;
		} else if (c === "{") {
			depth++;
		} else if (c === "}" && depth > 0) {
			depth--;
		}
	}
	return depth > 0;
}

/**
 * Typing the `>` that ends an opening tag (`<div class="x">`) puts its
 * closing tag after the cursor, as HTML editors do. Not for `/>`, closing
 * tags, void elements, or inside code (`<script>`, `<style>`, `{…}`).
 */
function autoCloseTag(e) {
	if (e.contentChanges.length !== 1 || e.reason) return;
	const ch = e.contentChanges[0];
	if (ch.text !== ">" || ch.rangeLength !== 0) return;
	const doc = e.document;
	const editor = vscode.window.activeTextEditor;
	if (!editor || editor.document !== doc) return;
	const end = doc.offsetAt(ch.range.start) + 1;
	const text = doc.getText();
	// the opening tag the `>` ends: `<name` + attributes (braces and quotes
	// balanced) up to here, on any number of lines
	const start = text.lastIndexOf("<", end - 1);
	if (start < 0) return;
	const tagText = text.slice(start, end);
	const m = /^<([A-Za-z][\w.:-]*)([\s\S]*)>$/.exec(tagText);
	if (!m || VOID_TAGS.has(m[1]) || m[2].trimEnd().endsWith("/")) return;
	const attrs = m[2];
	let braces = 0;
	let quote = null;
	for (const c of attrs) {
		if (quote) {
			if (c === quote) quote = null;
		} else if (c === '"' || c === "'") quote = c;
		else if (c === "{") braces++;
		else if (c === "}") braces--;
	}
	// (a `>` inside an attribute value or an expression: not the tag's end)
	if (braces !== 0 || quote) return;
	if (inCodeAt(text, start)) return;
	const close = `</${m[1]}>`;
	const pos = doc.positionAt(end);
	editor.insertSnippet(new vscode.SnippetString(`$0${close}`), pos, { undoStopBefore: false, undoStopAfter: false });
}

/**
 * `bd ide-gen`'s error ("line:col: message", 1-based) as a squiggle on the
 * .svelte: on the word there (else the character). The rust-analyzer
 * diagnostics, from the last version that parsed, are hidden meanwhile.
 */
function showSyntaxError(doc, error) {
	if (!syntaxDiagnostics || !error) return;
	const m = /^(\d+):(\d+):\s*([\s\S]*)$/.exec(error);
	let range;
	let message = error;
	if (m) {
		const line = Math.min(Math.max(parseInt(m[1], 10) - 1, 0), doc.lineCount - 1);
		const col = Math.max(parseInt(m[2], 10) - 1, 0);
		const pos = new vscode.Position(line, Math.min(col, doc.lineAt(line).text.length));
		range = doc.getWordRangeAtPosition(pos, /[<{][#\/:]?[\w.-]*|[\w-]+/) || new vscode.Range(pos, pos.translate(0, 1));
		message = m[3];
	} else {
		range = new vscode.Range(0, 0, 0, 1);
	}
	const d = new vscode.Diagnostic(range, message, vscode.DiagnosticSeverity.Error);
	d.source = "bd-svelte";
	syntaxDiagnostics.set(doc.uri, [d]);
	broken.add(doc.uri.fsPath);
	diagnostics.delete(doc.uri);
}

function clearSyntaxError(doc) {
	if (!syntaxDiagnostics) return;
	if (broken.delete(doc.uri.fsPath)) syntaxDiagnostics.delete(doc.uri);
}

/** The shadow file as an open document holding `r.code` (rust-analyzer sees open documents' text). */
async function shadowDoc(r) {
	const doc = await vscode.workspace.openTextDocument(vscode.Uri.file(r.shadow));
	if (doc.getText() !== r.code) {
		const edit = new vscode.WorkspaceEdit();
		edit.replace(doc.uri, new vscode.Range(doc.positionAt(0), doc.positionAt(doc.getText().length)), r.code);
		await vscode.workspace.applyEdit(edit);
		await doc.save();
		// rust-analyzer has new text: inline types elsewhere may have changed too
		hintsChanged.fire();
	}
	return doc;
}

/** The component's map (props for markup completion in other files), kept current while typing. */
function writeMap(svelte, r) {
	const json = JSON.stringify({ svelte, shadow: r.shadow, component: path.basename(svelte, ".svelte"), props: r.props || [], rest: !!r.rest, map: r.map });
	const file = r.shadow.replace(/\.rs$/, ".map.json");
	try {
		if (!fs.existsSync(file) || fs.readFileSync(file, "utf8") !== json) fs.writeFileSync(file, json);
	} catch {}
}

const hintsChanged = new vscode.EventEmitter();
/** Empty hint answers per .svelte: rust-analyzer may still be loading the crate, so ask again. */
const hintRetries = new Map();
function retryHints(key, got) {
	if (got) return hintRetries.delete(key);
	const n = hintRetries.get(key) || 0;
	if (n >= 20) return; // a minute: the file just has nothing to hint
	hintRetries.set(key, n + 1);
	setTimeout(() => hintsChanged.fire(), 3000);
}

function toShadow(r, off) {
	for (const [s, c, len] of r.map) if (off >= s && off <= s + len) return c + (off - s);
	return undefined;
}

function fromShadow(r, off) {
	for (const [s, c, len] of r.map) if (off >= c && off <= c + len) return s + (off - c);
	return undefined;
}

function rangeBack(r, sdoc, doc, range) {
	const a = fromShadow(r, sdoc.offsetAt(range.start));
	const b = fromShadow(r, sdoc.offsetAt(range.end));
	if (a === undefined || b === undefined) return undefined;
	return new vscode.Range(doc.positionAt(a), doc.positionAt(b));
}

/** Map a request at `pos` in `doc` to the shadow; null if it isn't in Rust. */
async function forward(doc, pos) {
	const r = await regen(doc);
	if (!r) return null;
	const off = toShadow(r, doc.offsetAt(pos));
	if (off === undefined) return null;
	const sdoc = await shadowDoc(r);
	return { r, sdoc, spos: sdoc.positionAt(off) };
}

function isShadow(fsPath) {
	const parts = fsPath.split(path.sep);
	return fsPath.endsWith(".svelte.rs") && (parts.includes("bd_ui_ide") || parts.includes(".bd-ui"));
}

/** Generated build output (`target/…/out/bd_ui.rs`): never edit or show it. */
function isGenerated(fsPath) {
	return fsPath.split(path.sep).includes("target") || path.basename(fsPath) === "bd_ui.rs";
}

/**
 * For a shadow file: its map, the .svelte and both documents. Uses the live map
 * for open components, else the `.map.json` the last build or `bd ide-gen` wrote.
 */
async function shadowInfo(shadowPath) {
	let svelte = bySha.get(shadowPath);
	let r = svelte && shadows.get(svelte.fsPath);
	if (!r) {
		try {
			const j = JSON.parse(fs.readFileSync(shadowPath.replace(/\.rs$/, ".map.json"), "utf8"));
			svelte = vscode.Uri.file(j.svelte);
			r = { map: j.map, shadow: shadowPath };
		} catch {
			return undefined;
		}
	}
	const sdoc = await vscode.workspace.openTextDocument(vscode.Uri.file(shadowPath));
	const doc = await vscode.workspace.openTextDocument(svelte);
	return { r, svelte, sdoc, doc };
}

/** A location in a shadow file → the .svelte; elsewhere kept; generated code dropped. */
async function locationBack(loc) {
	const uri = loc.targetUri || loc.uri;
	const range = loc.targetSelectionRange || loc.targetRange || loc.range;
	if (isShadow(uri.fsPath)) {
		const info = await shadowInfo(uri.fsPath);
		if (!info) return undefined;
		const back = rangeBack(info.r, info.sdoc, info.doc, range);
		if (back) return new vscode.Location(info.svelte, back);
		// the shadow's own code (a live props builder's setter): follow its marker
		return generatedToSvelte(uri, range);
	}
	if (isGenerated(uri.fsPath)) return generatedToSvelte(uri, range);
	return new vscode.Location(uri, range);
}

/**
 * A definition in generated code (a component's struct, a prop's setter) → the
 * `.svelte` it came from, through the `/// bd-svelte: file:line:col` doc line the
 * compiler puts above it.
 */
function generatedToSvelte(uri, range) {
	let lines;
	try {
		lines = fs.readFileSync(uri.fsPath, "utf8").split("\n");
	} catch {
		return undefined;
	}
	for (let l = range.start.line; l >= Math.max(0, range.start.line - 3); l--) {
		const m = /bd-svelte: (.+):(\d+):(\d+)\s*$/.exec(lines[l] || "");
		if (m) return new vscode.Location(vscode.Uri.file(m[1]), new vscode.Position(+m[2] - 1, +m[3] - 1));
	}
	return undefined;
}

/** Locations without repeats (or undefined ones). */
function uniqueLocations(locs) {
	const seen = new Set();
	return locs.filter((l) => {
		if (!l) return false;
		const k = `${l.uri.fsPath}:${l.range.start.line}:${l.range.start.character}:${l.range.end.line}:${l.range.end.character}`;
		if (seen.has(k)) return false;
		seen.add(k);
		return true;
	});
}

/**
 * Cmd+click on a class name (`class:active`, `class="a active"`) → its rules in
 * this component's `<style>` (`.active`).
 */
function cssClassDefinition(doc, pos) {
	const wr = doc.getWordRangeAtPosition(pos, /[A-Za-z_][\w-]*/);
	if (!wr) return [];
	const name = doc.getText(wr);
	const line = doc.lineAt(pos.line).text;
	const before = line.slice(0, wr.start.character);
	const inClassDirective = before.endsWith("class:");
	// inside class="…": the last `class="` before the word isn't closed yet
	const q = before.lastIndexOf('class="');
	const inClassAttr = q >= 0 && !before.slice(q + 7).includes('"') && !/\{[^}]*$/.test(before.slice(q + 7));
	if (!inClassDirective && !inClassAttr) return [];
	const text = doc.getText();
	const style = /<style\b[^>]*>([\s\S]*?)<\/style>/.exec(text);
	if (!style) return [];
	const base = style.index + style[0].indexOf(">") + 1;
	const re = new RegExp(`\\.${name.replace(/[-]/g, "\\-")}(?![\\w-])`, "g");
	const out = [];
	for (let m; (m = re.exec(style[1])); ) {
		const a = base + m.index + 1;
		out.push(new vscode.Location(doc.uri, new vscode.Range(doc.positionAt(a), doc.positionAt(a + name.length))));
	}
	return out;
}

/** A rename's edits: shadow files → their .svelte, generated code dropped, the rest kept. */
async function workspaceEditBack(we) {
	const out = new vscode.WorkspaceEdit();
	const seen = new Set();
	for (const [uri, edits] of we.entries()) {
		if (isShadow(uri.fsPath)) {
			const info = await shadowInfo(uri.fsPath);
			if (!info) continue;
			for (const e of edits) {
				const range = rangeBack(info.r, info.sdoc, info.doc, e.range);
				// edits to code the shadow generated (not the author's text) have no .svelte place
				if (!range) continue;
				// one .svelte name can sit in the shadow twice (`{#if let}` bindings)
				const key = `${info.svelte.fsPath}:${info.doc.offsetAt(range.start)}:${info.doc.offsetAt(range.end)}`;
				if (seen.has(key)) continue;
				seen.add(key);
				out.replace(info.svelte, range, e.newText);
			}
		} else if (!isGenerated(uri.fsPath)) {
			for (const e of edits) out.replace(uri, e.range, e.newText);
		}
	}
	return out;
}

/**
 * An edit a completion makes elsewhere (an auto-import) → the .svelte. Inside the
 * author's text it maps directly; an import rust-analyzer put among the shadow's own
 * `use`s goes into the component's `<script lang="rust" module>` (created if missing).
 */
function additionalEditBack(r, sdoc, doc, te) {
	const range = rangeBack(r, sdoc, doc, te.range);
	if (range) return new vscode.TextEdit(range, te.newText);
	const use = te.newText.trim();
	if (!/^use\s[\s\S]*;$/.test(use)) return undefined;
	const text = doc.getText();
	const m = /<script\b[^>]*\bmodule\b[^>]*>/.exec(text);
	if (m) {
		const at = doc.positionAt(m.index + m[0].length);
		return new vscode.TextEdit(new vscode.Range(at, at), `\n\t${use}`);
	}
	const start = new vscode.Position(0, 0);
	return new vscode.TextEdit(new vscode.Range(start, start), `<script lang="rust" module>\n\t${use}\n</script>\n\n`);
}

// ------------------------------------------------------------------ markup

const ELEMENTS = [
	["div", "A box: flex container, block, scroll area…"],
	["text", "A run of text you can style on its own (bare text works anywhere)"],
	["input", "Single-line text field. `bind:value={state}`, `placeholder`"],
	["img", "An image (`src`)"],
	["svg", "An SVG icon (`src`), tinted with CSS `color`"],
];

const EVENTS = ["click", "mousedown", "mouseup", "mousemove", "mouseenter", "mouseleave", "keydown", "keyup", "focus", "blur", "wheel", "input", "change"];

/** [name, snippet after the name, docs] for elements */
const ELEMENT_ATTRS = [
	["class", '="$1"', "CSS classes (`class=\"a {b}\"` interpolates)"],
	["id", '="$1"', "`#id` in CSS"],
	["style", '="$1"', "Inline declarations"],
	["class:", "$1={$2}", "`class:name={cond}`: the class while `cond` is true"],
	["style:", "$1={$2}", "`style:prop={value}`: one declaration"],
	["bind:value", "={$1}", "Two-way binding to a `$state` String (inputs)"],
	["bind:this", "={$1}", "A `$state` that holds this element's node id"],
	...EVENTS.map((e) => ["on" + e, "={|e| $1}", `\`${e}\` handler; \`e: &Event\` (\`e.stop()\` stops it)`]),
	["placeholder", '="$1"', "Input hint text"],
	["src", '="$1"', "Image / SVG file"],
	["title", '="$1"', "Tooltip text"],
	["tabindex", '="${1:0}"', "Keyboard focus order (0: in document order)"],
	["disabled", "", "Inputs: not editable"],
	["window-control", '="${1|drag,close,min,max|}"', "Custom title bar: drag the window, or a window button"],
	["reveal", "={$1}", "Scrolled into view whenever this value changes"],
	["stick-to-bottom", "", "A scroll area that follows new content (logs)"],
	["{...", "$1}", "Spread a component's `..rest`"],
];

/** attributes a component with `..rest` takes (placed wherever it puts `{...rest}`) */
const COMPONENT_REST = [
	["class", '="$1"', "Classes, through the component's `..rest`"],
	["style", '="$1"', "Inline style, through the component's `..rest`"],
	["id", '="$1"', "`#id`, through the component's `..rest`"],
	["bind:", "$1={$2}", "Bind a `$bindable` prop to your `$state`"],
	...EVENTS.map((e) => ["on" + e, "={|e| $1}", `DOM \`${e}\` through the component's \`..rest\` (unless it's a prop)`]),
];

const BLOCKS = [
	["#if", "#if $1}\n\t$0\n{/if}", "Show when a condition holds"],
	["#if let", "#if let Some($1) = $2}\n\t$0\n{/if}", "Show when a pattern matches (the bindings are owned clones)"],
	["#each", "#each $1 as $2 ($3)}\n\t$0\n{/each}", "One block per item; `(key)` keeps rows' state when the list changes"],
	["#snippet", "#snippet $1($2)}\n\t$0\n{/snippet}", "Reusable markup; pass as a prop or `{@render name(..)}`"],
	["#key", "#key $1}\n\t$0\n{/key}", "Recreate the content when the value changes"],
	["#await", "#await $1}\n\t$2\n{:then $3}\n\t$0\n{/await}", "Run a future when mounted; pending / then / catch"],
	[":else", ":else}", ""],
	[":else if", ":else if $1}", ""],
	[":then", ":then $1}", ""],
	[":catch", ":catch $1}", ""],
	["@const", "@const $1 = $2}", "A local for the following markup"],
	["@render", "@render $1($2)}", "Render a snippet"],
	["/if", "/if}", ""],
	["/each", "/each}", ""],
];

/** The crate's components: name → { props, svelte }, from `.bd-ui/*.map.json`. */
function crateComponents(doc) {
	let dir = path.dirname(doc.uri.fsPath);
	while (dir !== path.dirname(dir) && !fs.existsSync(path.join(dir, "Cargo.toml"))) dir = path.dirname(dir);
	const out = new Map();
	let files = [];
	try {
		files = fs.readdirSync(path.join(dir, ".bd-ui")).filter((f) => f.endsWith(".map.json"));
	} catch {
		return out;
	}
	for (const f of files) {
		try {
			const j = JSON.parse(fs.readFileSync(path.join(dir, ".bd-ui", f), "utf8"));
			if (j.component) out.set(j.component, { props: j.props || [], rest: !!j.rest, svelte: j.svelte });
		} catch {}
	}
	return out;
}

/** Where the cursor is in markup: in a tag (name / attributes) or a `{` block tag. */
function markupContext(doc, pos) {
	const before = doc.getText(new vscode.Range(new vscode.Position(0, 0), pos));
	const lt = before.lastIndexOf("<");
	const gt = before.lastIndexOf(">");
	const open = before.lastIndexOf("{");
	const close = before.lastIndexOf("}");
	if (open > close && open > gt) {
		const t = before.slice(open + 1);
		if (/^[#:/@]?[\w ]*$/.test(t)) return { kind: "block", start: doc.positionAt(open + 1) };
		return null;
	}
	if (lt > gt) {
		const t = before.slice(lt + 1);
		if (/^[\w.]*$/.test(t)) return { kind: "tag", start: doc.positionAt(lt + 1) };
		// not inside a quoted value or a {…}
		if ((t.split('"').length - 1) % 2 === 1) return null;
		let depth = 0;
		for (const c of t) depth += c === "{" ? 1 : c === "}" ? -1 : 0;
		if (depth > 0) return null;
		const tag = (t.match(/^([\w.]+)/) || [])[1];
		const word = (t.match(/[\w:.\-{]*$/) || [""])[0];
		const used = new Set([...t.matchAll(/\s([\w:.\-]+)(?==|\s|$)/g)].map((m) => m[1]));
		return { kind: "attr", tag, used, start: pos.translate(0, -word.length) };
	}
	return null;
}

function snippetItem(label, snippet, detail, docs, kind, range, sort) {
	const it = new vscode.CompletionItem(label, kind);
	it.insertText = new vscode.SnippetString(snippet);
	if (detail) it.detail = detail;
	if (docs) it.documentation = new vscode.MarkdownString(docs);
	it.range = range;
	if (sort) it.sortText = sort;
	return it;
}

function markupCompletions(doc, pos) {
	const ctx = markupContext(doc, pos);
	if (!ctx) return undefined;
	const range = new vscode.Range(ctx.start, pos);
	const K = vscode.CompletionItemKind;
	if (ctx.kind === "block") {
		return BLOCKS.map(([l, s, d]) => snippetItem(l, s, "block", d, K.Keyword, range));
	}
	if (ctx.kind === "tag") {
		const items = ELEMENTS.map(([n, d]) => snippetItem(n, n, "element", d, K.Property, range, "1" + n));
		for (const [name, c] of crateComponents(doc)) {
			const req = c.props.filter((p) => p[2]).map((p, i) => ` ${p[0]}={\${${i + 1}}}`).join("");
			items.push(snippetItem(name, `${name}${req} />`, "component", "`" + path.basename(c.svelte) + "`", K.Class, range, "0" + name));
		}
		return items;
	}
	const isComponent = ctx.tag && /^[A-Z]/.test(ctx.tag);
	const items = [];
	if (isComponent) {
		const c = crateComponents(doc).get(ctx.tag.split(".").pop());
		for (const [name, ty, required] of c ? c.props : []) {
			if (ctx.used.has(name)) continue;
			const snip = ty === "bool" ? name : `${name}={$1}`;
			items.push(snippetItem(name, snip, `${ty}${required ? "  (required)" : ""}`, `Prop of \`${ctx.tag}\``, K.Field, range, (required ? "0" : "1") + name));
		}
		// undeclared attributes only for a component with `..rest` (unknown component: offer them)
		if (!c || c.rest) for (const [n, s, d] of COMPONENT_REST) if (!ctx.used.has(n)) items.push(snippetItem(n, n + s, "attribute", d, K.Property, range, "2" + n));
	} else {
		for (const [n, s, d] of ELEMENT_ATTRS) if (!ctx.used.has(n)) items.push(snippetItem(n, n + s, "attribute", d, K.Property, range, "1" + n));
	}
	return items;
}

function markupHover(doc, pos) {
	const wr = doc.getWordRangeAtPosition(pos, /[\w:.\-]+/);
	if (!wr) return undefined;
	const word = doc.getText(wr);
	const ctx = markupContext(doc, wr.start);
	if (!ctx) return undefined;
	if (ctx.kind === "tag") {
		const el = ELEMENTS.find(([n]) => n === word);
		if (el) return new vscode.Hover(new vscode.MarkdownString(`**<${word}>** element\n\n${el[1]}`), wr);
		const c = crateComponents(doc).get(word);
		if (c) {
			const props = c.props.map(([n, t, r]) => `- \`${n}: ${t}\`${r ? " (required)" : ""}`).join("\n");
			return new vscode.Hover(new vscode.MarkdownString(`**${word}** component (\`${path.basename(c.svelte)}\`)\n\n${props || "no props"}`), wr);
		}
	}
	if (ctx.kind === "attr") {
		const a = [...ELEMENT_ATTRS, ...COMPONENT_REST].find(([n]) => n === word || (n.endsWith(":") && word.startsWith(n)));
		if (a) return new vscode.Hover(new vscode.MarkdownString(a[2]), wr);
	}
	return undefined;
}

// ------------------------------------------------------------------ <style>
//
// CSS completions come from VS Code's own CSS language service, on a virtual
// `.css` document: this file with everything outside `<style>` blanked, so
// positions are the same in both. Property names are trimmed to the ones
// bd_ui supports (css-properties.json, kept current by a bd_css test).

const CSS_SCHEME = "bd-svelte-css";
/** virtual uri string -> its text */
const cssDocs = new Map();
/** svelte fsPath -> its current virtual uri string */
const cssDocOf = new Map();
let cssProperties = null;

function supportedProperties() {
	if (!cssProperties) {
		try {
			cssProperties = new Set(JSON.parse(fs.readFileSync(path.join(__dirname, "css-properties.json"), "utf8")));
		} catch {
			cssProperties = new Set();
		}
	}
	return cssProperties;
}

/** The `<style>` block's content as [start, end) offsets, or null. */
function styleRange(text) {
	const m = /<style\b[^>]*>/.exec(text);
	if (!m) return null;
	const start = m.index + m[0].length;
	const close = text.indexOf("</style>", start);
	return [start, close < 0 ? text.length : close];
}

/** `text` with everything outside [start, end) blanked (line breaks kept). */
function blankOutside(text, [start, end]) {
	const blank = (t) => t.replace(/[^\r\n]/g, " ");
	return blank(text.slice(0, start)) + text.slice(start, end) + blank(text.slice(end));
}

/** Class names used in the markup (`class="a {b}"`, `class:name`). */
function markupClasses(text) {
	const r = styleRange(text);
	const markup = r ? text.slice(0, r[0]) + text.slice(r[1]) : text;
	const out = new Set();
	for (const m of markup.matchAll(/\bclass="([^"]*)"/g)) {
		for (const c of m[1].replace(/\{[^}]*\}/g, " ").split(/\s+/)) if (/^[A-Za-z_][\w-]*$/.test(c)) out.add(c);
	}
	for (const m of markup.matchAll(/\bclass:([A-Za-z_][\w-]*)/g)) out.add(m[1]);
	return [...out].sort();
}

/** Inside a rule's `{ }` at `offset` of the style text (else: a selector). */
function inDeclarations(style, offset) {
	let depth = 0;
	for (let i = 0; i < offset; i++) {
		const c = style[i];
		if (c === "/" && style[i + 1] === "*") {
			const e = style.indexOf("*/", i + 2);
			if (e < 0 || e >= offset) return depth > 0;
			i = e + 1;
		} else if (c === "{") depth++;
		else if (c === "}" && depth > 0) depth--;
	}
	return depth > 0;
}

/**
 * Squiggles for `<style>`: bd_css's errors (`bd ide-gen`'s "line:col: message",
 * a declaration it drops) and property names bd_ui doesn't support (ignored
 * without an error, like a browser would).
 */
function showCssProblems(doc, errors) {
	if (!cssDiagnostics) return;
	const out = [];
	for (const e of errors) {
		const m = /^(\d+):(\d+):\s*([\s\S]*)$/.exec(e);
		if (!m) continue;
		const line = Math.min(Math.max(parseInt(m[1], 10) - 1, 0), doc.lineCount - 1);
		const text = doc.lineAt(line).text;
		const col = Math.min(Math.max(parseInt(m[2], 10) - 1, 0), text.length);
		// the whole declaration from there (its value, usually)
		const end = text.indexOf(";", col);
		const range = new vscode.Range(line, col, line, end > col ? end : Math.max(text.length, col + 1));
		const d = new vscode.Diagnostic(range, m[3], vscode.DiagnosticSeverity.Warning);
		d.source = "bd_css";
		out.push(d);
	}
	const supported = supportedProperties();
	const text = doc.getText();
	const r = styleRange(text);
	if (r && supported.size) {
		const style = text.slice(r[0], r[1]);
		// (`name:` followed by a `{` before any `;`/`}` is a selector: `a:hover {`)
		const re = /(^|[;{\s])(-?[a-zA-Z][\w-]*)\s*:(?![^;{}]*\{)/g;
		for (let m; (m = re.exec(style)); ) {
			const name = m[2].toLowerCase();
			const at = r[0] + m.index + m[1].length;
			if (supported.has(name) || !inDeclarations(style, at - r[0])) continue;
			const d = new vscode.Diagnostic(
				new vscode.Range(doc.positionAt(at), doc.positionAt(at + m[2].length)),
				`\`${m[2]}\` isn't supported by bd_ui: it's ignored`,
				vscode.DiagnosticSeverity.Warning,
			);
			d.source = "bd_css";
			out.push(d);
		}
	}
	cssDiagnostics.set(doc.uri, out);
}

/** Completions at `pos` if it's inside `<style>`, else null. */
async function cssCompletions(doc, pos, cctx) {
	const text = doc.getText();
	const r = styleRange(text);
	const off = doc.offsetAt(pos);
	if (!r || off < r[0] || off > r[1]) return null;
	// a new uri per version: VS Code keeps a virtual document's first text
	const uri = vscode.Uri.from({ scheme: CSS_SCHEME, path: `/${doc.version}${doc.uri.path}.css` });
	const old = cssDocOf.get(doc.uri.fsPath);
	if (old && old !== uri.toString()) cssDocs.delete(old);
	cssDocs.set(uri.toString(), blankOutside(text, r));
	cssDocOf.set(doc.uri.fsPath, uri.toString());
	const list = (await vscode.commands.executeCommand("vscode.executeCompletionItemProvider", uri, pos, cctx.triggerCharacter)) || new vscode.CompletionList([]);
	const supported = supportedProperties();
	const label = (it) => (typeof it.label === "string" ? it.label : it.label.label);
	list.items = list.items.filter((it) => it.kind !== vscode.CompletionItemKind.Property || supported.size === 0 || supported.has(label(it)));
	// selectors: this component's own classes
	const style = text.slice(r[0], r[1]);
	if (!inDeclarations(style, off - r[0])) {
		const before = doc.lineAt(pos.line).text.slice(0, pos.character);
		const m = /\.([\w-]*)$/.exec(before);
		if (m) {
			const range = new vscode.Range(pos.translate(0, -m[1].length), pos);
			for (const c of markupClasses(text)) {
				const it = new vscode.CompletionItem(c, vscode.CompletionItemKind.Class);
				it.range = range;
				it.detail = "class in this component";
				it.sortText = "0" + c;
				list.items.push(it);
			}
		}
	}
	return list;
}

const SELECTOR = { language: "bd-svelte" };

exports.activate = (ctx) => {
	log = vscode.window.createOutputChannel("bd-svelte", { log: true });
	ctx.subscriptions.push(log);
	diagnostics = vscode.languages.createDiagnosticCollection("bd-svelte");
	ctx.subscriptions.push(diagnostics);
	syntaxDiagnostics = vscode.languages.createDiagnosticCollection("bd-svelte syntax");
	ctx.subscriptions.push(syntaxDiagnostics);
	cssDiagnostics = vscode.languages.createDiagnosticCollection("bd-svelte css");
	ctx.subscriptions.push(cssDiagnostics);
	ctx.subscriptions.push(
		vscode.workspace.registerTextDocumentContentProvider(CSS_SCHEME, {
			provideTextDocumentContent: (uri) => cssDocs.get(uri.toString()) || "",
		}),
	);
	ctx.subscriptions.push(
		vscode.workspace.onDidCloseTextDocument((doc) => {
			if (broken.delete(doc.uri.fsPath)) syntaxDiagnostics.delete(doc.uri);
			if (doc.languageId === "bd-svelte") cssDiagnostics.delete(doc.uri);
		}),
	);

	// rust-analyzer also reports on the shadow files themselves (they must stay open
	// for unsaved text to count). `.bd-ui` is in `files.exclude`; turn on the Problems
	// panel's "Exclude Files" filter once per workspace so those duplicates are hidden
	// (the same problems are shown on the .svelte).
	if (!ctx.workspaceState.get("bdSvelte.excludedFilesFilter")) {
		vscode.commands.executeCommand("problems.action.toggleExcludedFiles").then(
			() => ctx.workspaceState.update("bdSvelte.excludedFilesFilter", true),
			() => {},
		);
	}

	ctx.subscriptions.push(
		vscode.languages.registerCompletionItemProvider(
			SELECTOR,
			{
				async provideCompletionItems(doc, pos, _token, cctx) {
					const css = await cssCompletions(doc, pos, cctx);
					if (css) return css;
					const f = await forward(doc, pos);
					if (!f) return markupCompletions(doc, pos);
					const list = await vscode.commands.executeCommand("vscode.executeCompletionItemProvider", f.sdoc.uri, f.spos, cctx.triggerCharacter, 20);
					if (!list) return undefined;
					for (const it of list.items) {
						if (it.range instanceof vscode.Range) {
							it.range = rangeBack(f.r, f.sdoc, doc, it.range);
						} else if (it.range) {
							const inserting = rangeBack(f.r, f.sdoc, doc, it.range.inserting);
							const replacing = rangeBack(f.r, f.sdoc, doc, it.range.replacing);
							it.range = inserting && replacing ? { inserting, replacing } : undefined;
						}
						// edits elsewhere (auto-imports) → the .svelte (or its module script)
						if (it.additionalTextEdits) {
							it.additionalTextEdits = it.additionalTextEdits.map((te) => additionalEditBack(f.r, f.sdoc, doc, te)).filter(Boolean);
						}
					}
					return list;
				},
			},
			".",
			":",
			"<",
			" ",
			"{",
			"#",
			"@",
			"/",
		),
		vscode.languages.registerHoverProvider(SELECTOR, {
			async provideHover(doc, pos) {
				const f = await forward(doc, pos);
				if (!f) return markupHover(doc, pos);
				const hovers = await vscode.commands.executeCommand("vscode.executeHoverProvider", f.sdoc.uri, f.spos);
				const h = hovers && hovers[0];
				if (!h) return undefined;
				return new vscode.Hover(h.contents, h.range && rangeBack(f.r, f.sdoc, doc, h.range));
			},
		}),
		vscode.languages.registerDefinitionProvider(SELECTOR, {
			async provideDefinition(doc, pos) {
				const css = cssClassDefinition(doc, pos);
				const f = await forward(doc, pos);
				if (!f) return css;
				const locs = (await vscode.commands.executeCommand("vscode.executeDefinitionProvider", f.sdoc.uri, f.spos)) || [];
				return uniqueLocations([...(await Promise.all(locs.map(locationBack))), ...css]);
			},
		}),
		vscode.languages.registerReferenceProvider(SELECTOR, {
			async provideReferences(doc, pos) {
				const f = await forward(doc, pos);
				if (!f) return undefined;
				const locs = (await vscode.commands.executeCommand("vscode.executeReferenceProvider", f.sdoc.uri, f.spos)) || [];
				return uniqueLocations(await Promise.all(locs.map(locationBack)));
			},
		}),
		vscode.languages.registerRenameProvider(SELECTOR, {
			async prepareRename(doc, pos) {
				const f = await forward(doc, pos);
				if (!f) throw new Error("Not Rust code");
				const p = await vscode.commands.executeCommand("vscode.prepareRename", f.sdoc.uri, f.spos);
				if (!p) throw new Error("This can't be renamed");
				const range = rangeBack(f.r, f.sdoc, doc, p.range || p);
				if (!range) throw new Error("This can't be renamed here");
				return { range, placeholder: p.placeholder || doc.getText(range) };
			},
			async provideRenameEdits(doc, pos, newName) {
				const f = await forward(doc, pos);
				if (!f) return undefined;
				const we = await vscode.commands.executeCommand("vscode.executeDocumentRenameProvider", f.sdoc.uri, f.spos, newName);
				return we ? workspaceEditBack(we) : undefined;
			},
		}),
		// rust-analyzer's inline type hints (`count: i32`, parameter names), live
		vscode.languages.registerInlayHintsProvider(SELECTOR, {
			onDidChangeInlayHints: hintsChanged.event,
			async provideInlayHints(doc, range) {
				const r = await regen(doc);
				if (!r) {
					log.warn(`inlay hints: no shadow for ${doc.uri.fsPath}`);
					return [];
				}
				const sdoc = await shadowDoc(r);
				const all = new vscode.Range(sdoc.positionAt(0), sdoc.positionAt(sdoc.getText().length));
				const hints = (await vscode.commands.executeCommand("vscode.executeInlayHintProvider", sdoc.uri, all)) || [];
				retryHints(doc.uri.fsPath, hints.length > 0);
				const out = [];
				const at = new Map(); // .svelte offset → [shadow offset, index in out]
				for (const h of hints) {
					const soff = sdoc.offsetAt(h.position);
					const off = fromShadow(r, soff);
					if (off === undefined) continue; // on the shadow's own code
					const pos = doc.positionAt(off);
					if (!range.contains(pos)) continue;
					// label parts link into the shadow / generated code: keep the text, map links
					const label =
						typeof h.label === "string"
							? h.label
							: h.label.map((p) => {
									const part = new vscode.InlayHintLabelPart(p.value);
									part.tooltip = p.tooltip;
									return part;
								});
					const m = new vscode.InlayHint(pos, label, h.kind);
					m.paddingLeft = h.paddingLeft;
					m.paddingRight = h.paddingRight;
					m.tooltip = h.tooltip;
					// one name twice in the shadow (`{#if let}`: matched, then owned): keep the owned type
					const key = `${off}:${h.kind}`;
					const prev = at.get(key);
					if (prev) {
						if (prev[0] < soff) out[prev[1]] = m;
						continue;
					}
					at.set(key, [soff, out.length]);
					out.push(m);
				}
				log.info(`inlay hints: ${hints.length} from rust-analyzer for ${sdoc.uri.fsPath} (language ${sdoc.languageId}), ${out.length} shown in ${path.basename(doc.uri.fsPath)} lines ${range.start.line + 1}-${range.end.line + 1}`);
				return out;
			},
		}),
		vscode.languages.registerSignatureHelpProvider(
			SELECTOR,
			{
				async provideSignatureHelp(doc, pos, _token, sctx) {
					const f = await forward(doc, pos);
					if (!f) return undefined;
					return vscode.commands.executeCommand("vscode.executeSignatureHelpProvider", f.sdoc.uri, f.spos, sctx.triggerCharacter);
				},
			},
			"(",
			",",
		),
	);

	// rust-analyzer's diagnostics on a shadow file → the .svelte it came from
	ctx.subscriptions.push(
		vscode.languages.onDidChangeDiagnostics((e) => {
			for (const uri of e.uris) {
				const svelte = bySha.get(uri.fsPath);
				if (!svelte || broken.has(svelte.fsPath)) continue;
				const r = shadows.get(svelte.fsPath);
				const sdoc = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === uri.fsPath);
				const doc = vscode.workspace.textDocuments.find((d) => d.uri.fsPath === svelte.fsPath);
				if (!r || !sdoc || !doc) continue;
				const mapped = [];
				for (const d of vscode.languages.getDiagnostics(uri)) {
					if (d.severity > vscode.DiagnosticSeverity.Warning) continue;
					const range = rangeBack(r, sdoc, doc, d.range);
					if (!range) continue;
					const m = new vscode.Diagnostic(range, d.message, d.severity);
					m.source = "rust-analyzer";
					m.code = d.code;
					mapped.push(m);
				}
				diagnostics.set(svelte, mapped);
			}
		}),
	);

	// keep the shadow in step with typing (diagnostics as you type)
	let timer;
	ctx.subscriptions.push(
		vscode.workspace.onDidChangeTextDocument((e) => {
			if (e.document.languageId !== "bd-svelte") return;
			autoCloseTag(e);
			clearTimeout(timer);
			timer = setTimeout(async () => {
				const r = await regen(e.document);
				if (r) await shadowDoc(r);
			}, 250);
		}),
		vscode.workspace.onDidOpenTextDocument(async (doc) => {
			if (doc.languageId !== "bd-svelte") return;
			const r = await regen(doc);
			if (r) await shadowDoc(r);
		}),
		vscode.workspace.onDidSaveTextDocument((doc) => {
			if (doc.languageId === "bd-svelte") {
				vscode.commands.executeCommand("rust-analyzer.runFlycheck").then(undefined, () => {});
			}
		}),
	);
	for (const doc of vscode.workspace.textDocuments) {
		if (doc.languageId === "bd-svelte") regen(doc).then((r) => r && shadowDoc(r));
	}
};

exports.deactivate = () => {};

// for tests (no VS Code needed)
exports.__test = { markupCompletions, markupHover, markupContext, cssClassDefinition, styleRange, blankOutside, markupClasses, inDeclarations, showCssProblems, setCssDiagnostics: (c) => (cssDiagnostics = c) };
