<script lang="ts">
  import type { PostFilter } from '../../lib/types';
  import { fmt, t } from '../state/app.svelte';
  import Segmented from '../components/Segmented.svelte';
  import Select from '../components/Select.svelte';
  import TermsInput from '../components/TermsInput.svelte';

  interface Props {
    value: PostFilter;
    onchange: (value: PostFilter) => void;
    /** Show the post rules (keywords, skip words, limit). */
    posts?: boolean;
  }

  let { value, onchange, posts = true }: Props = $props();

  function patch(change: Partial<PostFilter>) {
    onchange({ ...value, ...change });
  }

  const LIMITS = [0, 1, 5, 10, 25, 50, 100, 250, 500];
  const [MB, GB] = [1024, 1024 * 1024];
  const SMALLEST = [0, 50, 100, 250, 500, MB, 5 * MB, 10 * MB, 50 * MB];
  const LARGEST = [0, MB, 5 * MB, 10 * MB, 50 * MB, 100 * MB, 500 * MB, GB, 2 * GB, 5 * GB];
  /** The choices, with the value in use among them wherever it came from. */
  const choices = (list: number[], value: number, label: (n: number) => string) =>
    (list.includes(value) ? list : [...list, value].sort((a, b) => a - b)).map((n) => ({
      value: n,
      label: label(n),
    }));
  const size = (kb: number) => (kb ? fmt.bytes(kb * 1024) : t('filter.anySize'));
</script>

<div class="editor">
  {#if posts}
    <div class="rule">
      <span class="label">{t('filter.keywords')}</span>
      <TermsInput
        label={t('filter.keywords')}
        placeholder={t(value.allKeywords ? 'filter.keywordsAllHint' : 'filter.keywordsHint')}
        value={value.keywords}
        onchange={(keywords) => patch({ keywords })}
      />
      {#if value.keywords.length > 1}
        <div class="match">
          <Segmented
            size="sm"
            label={t('filter.match')}
            value={value.allKeywords ? 'all' : 'any'}
            onchange={(match) => patch({ allKeywords: match === 'all' })}
            options={[
              { value: 'any', label: t('filter.matchAny') },
              { value: 'all', label: t('filter.matchAll') },
            ]}
          />
        </div>
      {/if}
    </div>
    <div class="rule">
      <span class="label">{t('filter.skipWords')}</span>
      <TermsInput
        label={t('filter.skipWords')}
        placeholder={t('filter.skipWordsHint')}
        value={value.skipWords}
        onchange={(skipWords) => patch({ skipWords })}
      />
    </div>
    <div class="row">
      <div class="rule">
        <span class="label">{t('filter.scope')}</span>
        <Segmented
          size="sm"
          label={t('filter.scope')}
          value={value.scope}
          onchange={(scope) => patch({ scope })}
          options={[
            { value: 'title', label: t('filter.scopeTitle'), icon: 'tag' },
            { value: 'all', label: t('filter.scopeAll'), icon: 'text' },
          ]}
        />
      </div>
      <div class="rule">
        <span class="label">{t('filter.maxPosts')}</span>
        <Select
          label={t('filter.maxPosts')}
          value={value.maxPosts}
          onchange={(maxPosts) => patch({ maxPosts })}
          options={choices(LIMITS, value.maxPosts, (n) =>
            n === 0 ? t('filter.noLimit') : t('filter.newest', { count: n }),
          )}
        />
      </div>
    </div>
  {/if}
  <div class="rule">
    <span class="label">{t('filter.extensions')}</span>
    <TermsInput
      extensions
      label={t('filter.extensions')}
      placeholder={t('filter.extensionsHint')}
      value={value.extensions}
      onchange={(extensions) => patch({ extensions })}
    />
  </div>
  <div class="rule">
    <span class="label">{t('filter.skipExtensions')}</span>
    <TermsInput
      extensions
      label={t('filter.skipExtensions')}
      placeholder={t('filter.skipExtensionsHint')}
      value={value.skipExtensions}
      onchange={(skipExtensions) => patch({ skipExtensions })}
    />
  </div>
  <div class="rule">
    <span class="label">{t('filter.fileSkipWords')}</span>
    <TermsInput
      label={t('filter.fileSkipWords')}
      placeholder={t('filter.fileSkipWordsHint')}
      value={value.fileSkipWords}
      onchange={(fileSkipWords) => patch({ fileSkipWords })}
    />
  </div>
  <div class="row">
    <div class="rule">
      <span class="label">{t('filter.minSize')}</span>
      <Select
        label={t('filter.minSize')}
        value={value.minSizeKb}
        onchange={(minSizeKb) => patch({ minSizeKb })}
        options={choices(SMALLEST, value.minSizeKb, size)}
      />
    </div>
    <div class="rule">
      <span class="label">{t('filter.maxSize')}</span>
      <Select
        label={t('filter.maxSize')}
        value={value.maxSizeKb}
        onchange={(maxSizeKb) => patch({ maxSizeKb })}
        options={choices(LARGEST, value.maxSizeKb, size)}
      />
    </div>
  </div>
  <p class="hint">{t('filter.hint')}</p>
</div>

<style>
  .editor {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 14px;
    min-width: 0;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 14px 24px;
  }
  .match {
    justify-self: start;
  }
  .rule {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 6px;
    min-width: 0;
  }
  .label {
    font-size: var(--fs-sm);
    font-weight: 600;
    color: var(--text-dim);
  }
  .hint {
    margin: 0;
    font-size: var(--fs-xs);
    color: var(--text-faint);
  }
</style>
