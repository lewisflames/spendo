<script lang="ts">
  import NamedListPage from '$lib/features/manage/named-list-page.svelte';
  import { PAGE_META } from '$lib/features/nav/page-meta';
  import { loadTags } from '$lib/stores/catalog.svelte';
  import { deleteTag, renameTag } from '$lib/tauri';
  import { MAX_TAG_LEN, normalizeTagName, tagListHref, tagNameError } from './tag-utils';
  import Tags from '@lucide/svelte/icons/tags';
</script>

<NamedListPage
  meta={PAGE_META.tags}
  noun="tag"
  icon={Tags}
  fetch={loadTags}
  rename={renameTag}
  remove={deleteTag}
  normalize={normalizeTagName}
  nameError={tagNameError}
  maxLength={MAX_TAG_LEN}
  listHref={tagListHref}
  emptyTitle="No tags yet"
  emptyDescription="Add one to any transaction, like “Summer trip” or “Deductible”."
  deleteHint="Delete. Transactions stay, just without this tag"
/>
