<script lang="rust" module>
	use super::super::widgets::Field;
	use crate::session::Session;
</script>

<script lang="rust">
	let session = get_context::<Session>().unwrap();
</script>

<div class="panel">
	{#if let Some(i) = session.info.get()}
		<text class="section">BetterDiscord</text>
		<div class="fields">
			<Field name="version" value={i.version.clone()} />
			<Field name="Phoenix build" value={i.phoenix_build.clone().unwrap_or_else(|| "?".into())} />
			<Field name="pid" value={i.pid.to_string()} />
			<Field name="uptime" value={format!("{:.0}s", i.uptime_ms as f64 / 1000.0)} />
			<Field name="frames" value={i.frames.to_string()} />
			<Field name="executable" value={i.exe.clone()} mono />
		</div>
		<text class="section">Hooks & features</text>
		<div class="hooks">
			{#each i.hooks as h (h.name.clone())}
				<div class="hook">
					{#if h.ok}<text class="ok mark">●</text>{:else}<text class="err mark">●</text>{/if}
					<text class="name">{h.name}</text>
					<text class="detail">{h.detail}</text>
				</div>
			{/each}
		</div>
	{:else}
		<text class="empty">No runtime info yet.</text>
	{/if}
</div>

<style>
	.panel {
		display: flex;
		flex-direction: column;
		flex: 1;
		overflow: scroll;
		padding: 4px 14px 14px 14px;
	}
	.section {
		padding: 12px 0px 6px 0px;
		font-size: 11px;
		font-weight: 700;
		color: var(--muted);
	}
	.fields {
		display: flex;
		flex-direction: column;
		width: 680px;
	}
	.hooks {
		display: flex;
		flex-direction: column;
		border-top: 1px solid var(--border-soft);
	}
	.hook {
		display: flex;
		flex-direction: row;
		gap: 10px;
		padding: 3px 0px;
		font-size: 12px;
		border-bottom: 1px solid var(--border-soft);
	}
	.mark {
		width: 12px;
		font-size: 10px;
	}
	.ok {
		color: var(--ok);
	}
	.err {
		color: var(--err);
	}
	.name {
		width: 230px;
		font-family: monospace;
		font-size: 11px;
		color: var(--tag);
	}
	.detail {
		flex: 1;
		color: var(--text);
	}
	.empty {
		padding: 10px 0px;
		color: var(--muted);
	}
</style>
