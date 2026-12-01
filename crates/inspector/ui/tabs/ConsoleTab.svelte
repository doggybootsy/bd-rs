<script lang="rust" module>
	use super::super::widgets::{IconButton, TextField};
	use crate::session::{Session, clock, icon, level_idx};

	/// lines kept on screen (oldest dropped first); the rest stay in memory
	const SHOWN: usize = 1000;
	/// Chrome's level buttons → minimum level index (TRACE..ERROR)
	const LEVEL_BUTTONS: [(&str, usize); 4] = [("Verbose", 0), ("Info", 2), ("Warnings", 3), ("Errors", 4)];
</script>

<script lang="rust">
	let session = get_context::<Session>().unwrap();
	let lines = $derived({
		let f = session.log_filter.get().to_lowercase();
		let min = session.min_level.get();
		session.logs.with(|logs| {
			let mut v: Vec<_> = logs
				.iter()
				.rev()
				.filter(|l| level_idx(&l.level) >= min)
				.filter(|l| f.is_empty() || l.message.to_lowercase().contains(&f) || l.target.to_lowercase().contains(&f))
				.take(SHOWN)
				.cloned()
				.collect();
			v.reverse();
			v
		})
	});
</script>

<div class="panel">
	<div class="toolbar">
		<IconButton icon={icon("clear")} onclick={move |_| session.logs.set(Vec::new())} />
		<div class="sep"></div>
		<TextField bind:value={session.log_filter} placeholder="Filter" />
		{#each LEVEL_BUTTONS as (name, lvl) (name)}
			<text class="level" class:active={session.min_level.get() == lvl} onclick={move |_| session.min_level.set(lvl)}>{name}</text>
		{/each}
		<div class="spacer"></div>
		<text class="count">{lines.len()} of {session.logs.with(|l| l.len())} messages</text>
	</div>
	<div class="log" stick-to-bottom="">
		{#each lines as l}
			<div class="msg" class:warn={l.level == "WARN"} class:err={l.level == "ERROR"} class:verbose={l.level == "DEBUG" || l.level == "TRACE"}>
				{#if l.level == "ERROR"}
					<svg src={icon("error")} class="icon" />
				{:else if l.level == "WARN"}
					<svg src={icon("warn")} class="icon" />
				{:else}
					<div class="icon"></div>
				{/if}
				<text class="text">{l.message}</text>
				<text class="source">{l.target}</text>
				<text class="time">{clock(l.ts_ms)}</text>
			</div>
		{:else}
			<text class="empty">No messages.</text>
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
		gap: 6px;
		padding: 3px 6px;
		background-color: var(--toolbar);
		border-bottom: 1px solid var(--border);
	}
	.sep {
		width: 1px;
		height: 16px;
		background-color: var(--border);
	}
	.level {
		padding: 2px 7px;
		border-radius: 3px;
		font-size: 12px;
		color: var(--muted);
	}
	.level:hover {
		color: var(--text);
		background-color: var(--hover);
	}
	.level.active {
		color: var(--text);
		background-color: var(--selected);
	}
	.spacer {
		flex: 1;
	}
	.count {
		font-size: 11px;
		color: var(--muted);
	}
	.log {
		display: flex;
		flex-direction: column;
		flex: 1;
		overflow-x: hidden;
		overflow-y: scroll;
		font-family: monospace;
		font-size: 11px;
	}
	.msg {
		display: flex;
		flex-direction: row;
		align-items: flex-start;
		gap: 6px;
		padding: 2px 8px;
		border-bottom: 1px solid var(--border-soft);
		color: var(--text);
	}
	.msg.verbose {
		color: var(--muted);
	}
	.msg.warn {
		background-color: var(--warn-bg);
		border-bottom-color: var(--warn-border);
		color: var(--warn);
	}
	.msg.err {
		background-color: var(--err-bg);
		border-bottom-color: var(--err-border);
		color: var(--err);
	}
	.icon {
		width: 12px;
		height: 12px;
		margin-top: 2px;
		flex-shrink: 0;
	}
	.text {
		flex: 1;
		/* shrink to the space left, so long messages wrap instead of overflowing */
		min-width: 0px;
	}
	.source {
		color: var(--link);
		flex-shrink: 0;
	}
	.time {
		color: var(--muted);
		flex-shrink: 0;
	}
	.empty {
		padding: 10px;
		color: var(--muted);
	}
</style>
