<script lang="rust" module>
	use super::super::widgets::IconButton;
	use crate::session::{Session, css_property_names, icon, selector_names, sheet_report};
</script>

<script lang="rust">
	let session = get_context::<Session>().unwrap();
	let report = $derived(sheet_report(&session.style.get(), &session.css_text.get()));
	let properties = css_property_names();
	let selectors = $derived(selector_names(&session.style.get()));
	// problems, marked in the editor
	let diagnostics = $derived(
		report
			.problems
			.iter()
			.map(|(e, l, c, _)| format!("{l},{c},{}", if *e { "error" } else { "warning" }))
			.collect::<Vec<_>>()
			.join("\n"),
	);
	// the stylesheet is saved as it changes
	$effect(move || {
		let _ = session.css_text.get();
		session.save_settings();
		session.apply_css();
	});
</script>

<div class="panel">
	<div class="toolbar">
		<text class="hint">Applied to Phoenix as you type: background-color, border-color, border-width, border-radius, opacity (on elements that draw a background or border).</text>
	</div>
	<div class="body">
		<input class="editor" multiline lang="css" line-numbers placeholder="/* a stylesheet */" complete-properties={properties.clone()} complete-selectors={selectors.clone()} diagnostics={diagnostics.clone()} bind:value={session.css_text} />
		<div class="side">
			<text class="section">Problems</text>
			{#each report.problems as (is_err, line, col, msg), i (i)}
				<div class="problem" class:err={is_err}>
					<text class="where">{line}:{col}</text>
					<text class="msg">{msg}</text>
				</div>
			{:else}
				<text class="none">None</text>
			{/each}
			<text class="section">Rules</text>
			{#each report.rules as (sel, line, matches), i (i)}
				<div class="rule">
					<text class="where">{line}</text>
					<text class="sel">{sel}</text>
					{#if let Ok(n) = matches}
						<text class="count" class:zero={n == 0}>{n}</text>
					{:else}
						<text class="count bad">error</text>
					{/if}
					<IconButton icon={icon("target")} onclick={move |_| session.show_matches(sel.clone())} />
				</div>
			{:else}
				<text class="none">No rules yet</text>
			{/each}
		</div>
	</div>
</div>

<style>
	.panel {
		display: flex;
		flex-direction: column;
		flex: 1;
		min-height: 0px;
	}
	.toolbar {
		display: flex;
		flex-direction: row;
		align-items: center;
		padding: 6px 10px;
		background-color: var(--toolbar);
		border-bottom: 1px solid var(--border);
	}
	.hint {
		font-size: 12px;
		color: var(--muted);
	}
	.body {
		display: flex;
		flex-direction: row;
		flex: 1;
		min-height: 0px;
	}
	.editor {
		flex: 1;
		min-width: 0px;
		padding: 8px 10px;
		background-color: var(--bg);
		color: var(--text);
		font-family: monospace;
		font-size: 12px;
		line-height: 18px;
	}
	.side {
		display: flex;
		flex-direction: column;
		width: 340px;
		overflow: scroll;
		border-left: 1px solid var(--border);
		background-color: var(--toolbar);
		padding-bottom: 8px;
	}
	.section {
		padding: 8px 10px 4px 10px;
		font-size: 11px;
		font-weight: 700;
		color: var(--muted);
	}
	.problem {
		display: flex;
		flex-direction: row;
		gap: 8px;
		padding: 3px 10px;
		font-size: 11px;
		color: var(--warn);
	}
	.problem.err {
		color: var(--err);
	}
	.where {
		width: 42px;
		flex-shrink: 0;
		font-family: monospace;
		color: var(--muted);
	}
	.msg {
		flex: 1;
		min-width: 0px;
	}
	.rule {
		display: flex;
		flex-direction: row;
		align-items: center;
		gap: 8px;
		padding: 1px 4px 1px 10px;
		font-size: 11px;
	}
	.sel {
		flex: 1;
		min-width: 0px;
		font-family: monospace;
		color: var(--text);
	}
	.count {
		color: var(--ok);
	}
	.count.zero {
		color: var(--muted);
	}
	.count.bad {
		color: var(--err);
	}
	.none {
		padding: 2px 10px;
		font-size: 11px;
		color: var(--muted);
	}
</style>
