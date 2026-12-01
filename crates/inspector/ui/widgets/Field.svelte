<script lang="rust">
	struct Props {
		name: String,
		value: String,
		mono: bool,
	}
	
	let Props { name, value, mono = false } = $props();
</script>

<div class="kv">
	<text class="k">{name}</text>
	<text class="v" class:mono>{value}</text>
</div>

<style>
	.kv {
		display: flex;
		flex-direction: row;
		gap: 10px;
		padding: 2px 0px;
		font-size: 12px;
	}
	.k {
		width: 96px;
		color: var(--attr);
		font-family: monospace;
		font-size: 11px;
	}
	.v {
		flex: 1;
		min-width: 0px;
		color: var(--text);
	}
	.mono {
		font-family: monospace;
		font-size: 11px;
		color: var(--value);
	}
</style>
