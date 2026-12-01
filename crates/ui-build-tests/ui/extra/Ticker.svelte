<script lang="rust">
	let mut ticks = $state(0);
</script>

<div class="ticker" onclick={|_| ticks += 1}>ticks {ticks}</div>
