<script lang="rust" module>
	use crate::session::BoxEdges;
</script>

<script lang="rust">
	struct Props {
		/// x, y, width, height (window points)
		frame: [f64; 4],
		edges: BoxEdges,
	}
	let Props { frame, edges } = $props();
	let size = $derived(format!("{} × {}", frame[2].round(), frame[3].round()));
</script>

<!-- like a browser's box model: margin › border › padding › content -->
<div class="model">
	<div class="ring margin">
		<text class="label">margin</text>
		<text class="v">{edges.margin[0].clone()}</text>
		<div class="mid">
			<text class="v side">{edges.margin[3].clone()}</text>
			<div class="ring border">
				<text class="label">border</text>
				<text class="v">{edges.border[0].clone()}</text>
				<div class="mid">
					<text class="v side">{edges.border[3].clone()}</text>
					<div class="ring padding">
						<text class="label">padding</text>
						<text class="v">{edges.padding[0].clone()}</text>
						<div class="mid">
							<text class="v side">{edges.padding[3].clone()}</text>
							<div class="content">
								<text>{size}</text>
							</div>
							<text class="v side">{edges.padding[1].clone()}</text>
						</div>
						<text class="v">{edges.padding[2].clone()}</text>
					</div>
					<text class="v side">{edges.border[1].clone()}</text>
				</div>
				<text class="v">{edges.border[2].clone()}</text>
			</div>
			<text class="v side">{edges.margin[1].clone()}</text>
		</div>
		<text class="v">{edges.margin[2].clone()}</text>
	</div>
	<text class="pos">x {frame[0].round()} · y {frame[1].round()} (window points)</text>
</div>

<style>
	.model {
		display: flex;
		flex-direction: column;
		align-items: center;
		gap: 6px;
		padding: 6px 0px;
		font-family: monospace;
		font-size: 10px;
	}
	.ring {
		display: flex;
		flex-direction: column;
		align-items: center;
		padding: 2px 6px 4px 6px;
		border: 1px dashed var(--muted);
	}
	.margin {
		background-color: rgba(246, 178, 107, 0.22);
	}
	.border {
		border-style: solid;
		border-color: var(--text);
		background-color: rgba(255, 229, 153, 0.22);
	}
	.padding {
		background-color: rgba(147, 196, 125, 0.25);
	}
	.label {
		align-self: flex-start;
		color: var(--muted);
	}
	.mid {
		display: flex;
		flex-direction: row;
		align-items: center;
	}
	.v {
		color: var(--text);
		line-height: 14px;
	}
	.side {
		width: 26px;
		text-align: center;
	}
	.content {
		display: flex;
		justify-content: center;
		align-items: center;
		min-width: 110px;
		height: 30px;
		border: 1px solid var(--box-border);
		background-color: rgba(111, 168, 220, 0.3);
		color: var(--text);
	}
	.pos {
		color: var(--muted);
	}
</style>
