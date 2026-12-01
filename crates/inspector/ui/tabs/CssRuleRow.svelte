<script lang="rust" module>
	use super::super::widgets::{Check, IconButton, TextField};
	use crate::session::{CssRule, Session, css_report, icon};
</script>

<script lang="rust">
	struct Props {
		rule: CssRule,
	}
	let Props { rule } = $props();
	let session = get_context::<Session>().unwrap();
	let report = $derived(css_report(&session.style.get(), &rule.selector.get(), &rule.decls.get()));
	let count = $derived(match &report.matches {
		Ok(0) => "no matches".to_string(),
		Ok(1) => "1 element".to_string(),
		Ok(n) => format!("{n} elements"),
		Err(_) => "selector error".to_string(),
	});
	let selector_error = $derived(report.matches.as_ref().err().cloned());
</script>

<div class="rule" class:off={!rule.on.get()}>
	<div class="line">
		<Check label="" bind:checked={rule.on} />
		<TextField bind:value={rule.selector} placeholder="selector" mono class="sel" />
		<text class="brace">{"{"}</text>
		<TextField bind:value={rule.decls} placeholder="property: value; …" mono class="decls" />
		<text class="brace">{"}"}</text>
		<text class="count" class:none={report.matches == Ok(0)} class:bad={report.matches.is_err()}>{count}</text>
		<IconButton icon={icon("target")} onclick={move |_| session.show_matches(rule.selector.get())} />
		<IconButton icon={icon("delete")} onclick={move |_| session.remove_css_rule(rule)} />
	</div>
	{#if let Some(e) = &selector_error}
		<text class="note err">{e}</text>
	{/if}
	{#each report.notes as (is_err, msg), i (i)}
		<text class="note" class:err={is_err}>{msg}</text>
	{/each}
</div>

<style>
	.rule {
		display: flex;
		flex-direction: column;
		padding: 4px 8px;
		border-bottom: 1px solid var(--border-soft);
	}
	.rule.off {
		opacity: 0.5;
	}
	.line {
		display: flex;
		flex-direction: row;
		align-items: center;
		gap: 4px;
	}
	.rule .sel {
		width: 260px;
	}
	.rule .decls {
		flex: 1;
		width: 100px;
		min-width: 0px;
	}
	.brace {
		color: var(--punct);
		font-family: monospace;
		font-size: 12px;
	}
	.count {
		width: 90px;
		padding-left: 6px;
		font-size: 11px;
		color: var(--ok);
	}
	.count.none {
		color: var(--muted);
	}
	.count.bad {
		color: var(--err);
	}
	.note {
		padding: 2px 0px 0px 32px;
		font-size: 11px;
		color: var(--warn);
	}
	.note.err {
		color: var(--err);
	}
</style>
