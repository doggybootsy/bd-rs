<script lang="rust">
	struct Props {
		width: f32,
		min: f32,
		max: f32,
	}
	
	let Props { width = $bindable(320.0), min = 200.0, max = 900.0 } = $props();
	// (pointer x, width) when the drag started
	let mut start = $state((0.0f32, 0.0f32));
</script>

<div
	class="handle"
	onmousedown={|e| start = (e.x, width)}
	onmousemove={|e| if e.pressed { width = (start.1 - (e.x - start.0)).clamp(min, max) }}
>
	<div class="line"></div>
</div>

<style>
	.handle {
		display: flex;
		flex-direction: row;
		justify-content: center;
		width: 7px;
		margin-left: -3px;
		margin-right: -3px;
		z-index: 2;
	}
	.line {
		width: 1px;
		background-color: var(--border);
	}
	.handle:hover .line {
		background-color: var(--accent);
	}
</style>
