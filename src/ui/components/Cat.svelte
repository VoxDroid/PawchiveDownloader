<script lang="ts">
  /** The cat in the look in use; the standard look has it in ink. */
  import { activeLook } from '../state/app.svelte';
  import { isHandLook } from '../looks/looks';
  import Mascot from './Mascot.svelte';

  let { size = 104 }: { size?: number } = $props();
  const look = $derived(activeLook());
</script>

<Mascot look={isHandLook(look) ? look : 'ink'} {size} />
