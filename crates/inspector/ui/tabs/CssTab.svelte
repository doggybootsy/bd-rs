<script lang="rust" module>
	use super::super::widgets::IconButton;
	use super::CssRuleRow;
	use crate::session::{Session, icon};
</script>

<script lang="rust">
	let session = get_context::<Session>().unwrap();
	// rules (and every field of every rule) are saved as they change
	$effect(move || {
		for r in session.css_rules.get() {
			let _ = (r.selector.get(), r.decls.get(), r.on.get());
		}
		session.save_settings();
	});
</script>

<div class="panel">
	<div class="toolbar">
		<IconButton icon={icon("add")} onclick={move |_| session.add_css_rule()} />
		<text class="hint">Rules checked against Phoenix's element tree. Not drawn into Phoenix yet (the paint tier is next).</text>
	</div>
	<div class="rules">
		{#each session.css_rules.get() as rule, i (i)}
			<CssRuleRow rule={rule} />
		{:else}
			<div class="empty">
				<text>No rules yet.</text>
				<text class="add" onclick={move |_| session.add_css_rule()}>Add a rule</text>
			</div>
		{/each}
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
		gap: 4px;
		padding: 2px 6px;
		background-color: var(--toolbar);
		border-bottom: 1px solid var(--border);
	}
	.hint {
		padding-left: 6px;
		font-size: 12px;
		color: var(--muted);
	}
	.rules {
		display: flex;
		flex-direction: column;
		overflow: scroll;
		flex: 1;
	}
	.empty {
		display: flex;
		flex-direction: row;
		gap: 8px;
		padding: 16px;
		color: var(--muted);
		font-size: 12px;
	}
	.add {
		color: var(--link);
	}
	.add:hover {
		text-decoration: underline;
	}
</style>
