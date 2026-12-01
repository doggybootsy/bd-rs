<script lang="rust">
	struct Props {
		icon: String,
		active: bool,
	}
	
	let Props { icon, active = false, ..rest } = $props();
</script>

<div class="ib" class:active {...rest}>
	<svg src={icon} class="glyph" />
</div>

<style>
	.ib {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 26px;
		height: 26px;
		border-radius: 4px;
		color: var(--icon);
	}
	.ib:hover {
		background-color: var(--hover);
		color: var(--text);
	}
	.ib.active {
		color: var(--accent);
	}
	.glyph {
		width: 15px;
		height: 15px;
	}
</style>
