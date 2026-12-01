<script lang="rust">
	struct Props {
		checked: bool,
		label: String,
	}
	
	let Props { checked = $bindable(false), label } = $props();
</script>

<div class="check" onclick={|_| checked = !checked}>
	<div class="box" class:on={checked}>{if checked { "✓" } else { "" }}</div>
	<text>{label}</text>
</div>

<style>
	.check {
		display: flex;
		flex-direction: row;
		align-items: center;
		gap: 5px;
		font-size: 12px;
		color: var(--muted);
	}
	.check:hover {
		color: var(--text);
	}
	.box {
		width: 12px;
		height: 12px;
		border-radius: 2px;
		border: 1px solid var(--muted);
		font-size: 10px;
		line-height: 12px;
		color: var(--bg);
		padding-left: 1px;
	}
	.box.on {
		background-color: var(--accent);
		border-color: var(--accent);
	}
</style>
