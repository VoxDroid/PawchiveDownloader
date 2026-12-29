import { describe, expect, it } from 'vitest';
import en from '../../src/lib/i18n/locales/en.json';
import { DICTIONARIES, TAG_IDS } from '../../src/lib/i18n';
import { fold, tagNames, tagWords } from '../../src/lib/tags';
import { LOCALES } from '../../src/lib/types';

const words = (query: string) => fold(query).split(/\s+/).filter(Boolean);

describe('the tags the computer finds', () => {
  it('have an id of plain letters and a name in every language, each its own', () => {
    expect(TAG_IDS).toHaveLength(276);
    for (const id of TAG_IDS) expect(id).toMatch(/^[a-z0-9]+(_[a-z0-9]+)*$/);
    for (const locale of LOCALES) {
      const names = TAG_IDS.map((id) => DICTIONARIES[locale][`aiTag.${id}`]);
      expect(names.filter(Boolean), locale).toHaveLength(TAG_IDS.length);
      expect(new Set(names.map((n) => fold(n!))).size, locale).toBe(TAG_IDS.length);
    }
    expect(en['aiTag.jack_o_lantern']).toBe("Jack-o'-lantern");
    expect(en['aiTag.orange_fruit']).toBe('Orange (fruit)');
  });

  it('are named in the language on show, and an unknown id is left out', () => {
    expect(tagNames(['blue_hair', 'no_such_tag', 'forest'], 'en')).toEqual(['Blue hair', 'Forest']);
    expect(tagNames(['forest'], 'de')).toEqual(['Wald']);
  });

  it('are found by the start of a word in their names', () => {
    const found = tagWords(words('hat'), 'en').hat!;
    expect(found).toContain('hat');
    expect(found).toContain('witch_hat');
    expect(tagWords(words('lant'), 'en').lant).toEqual([
      'jack_o_lantern',
      'lantern',
      'paper_lantern',
    ]);
  });

  it('match anywhere from four letters on, and a short word only at a start', () => {
    expect(tagWords(words('flower'), 'en').flower).toContain('sunflower');
    // "ain" is inside "rain" and "mountain" but starts no word.
    expect(tagWords(words('ain'), 'en')).toEqual({});
  });

  it('leave a single Latin letter alone, but not one of a script that packs words', () => {
    expect(tagWords(words('a'), 'en')).toEqual({});
    expect(tagWords(words('海'), 'zh_CN')['海']).toContain('ocean');
    expect(tagWords(words('눈'), 'ko')['눈']).toContain('snow');
    // Hangul is written with spaces: a longer word still has to start one.
    expect(tagWords(words('머리'), 'ko')['머리']).toContain('blue_hair');
  });

  it('take Cyrillic, Japanese and Thai', () => {
    expect(tagWords(words('Лес'), 'ru')['лес']).toEqual(['forest', 'bamboo_forest']);
    expect(tagWords(words('花'), 'ja')['花']).toContain('flower');
    expect(tagWords(words('แมว'), 'th')['แมว']).toContain('cat_ears');
  });

  it('take English names in any language', () => {
    expect(tagWords(words('forest'), 'de').forest).toEqual(['forest', 'bamboo_forest']);
  });

  it('take neighbouring words that are a whole name as that tag alone', () => {
    expect(tagWords(words('Blue Hair'), 'en')).toEqual({
      blue: ['blue_hair'],
      hair: ['blue_hair'],
    });
    const more = tagWords(words('full moon forest'), 'en');
    expect(more.full).toEqual(['full_moon']);
    expect(more.moon).toEqual(['full_moon']);
    expect(more.forest).toEqual(['forest', 'bamboo_forest']);
    // Two words that are no name each stand for their own.
    expect(tagWords(words('blue forest'), 'en').blue!.length).toBeGreaterThan(1);
  });

  it('give a word every tag it stands for once, and nothing for other words', () => {
    const twice = tagWords(words('night night zzzz'), 'en');
    expect(twice.night).toEqual(['night', 'night_sky']);
    expect(twice.zzzz).toBeUndefined();
    expect(tagWords(['x'], 'en', [])).toEqual({});
  });
});
