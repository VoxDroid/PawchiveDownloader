import type { Locale } from '../types';
import de from './locales/de.json';
import en from './locales/en.json';
import es from './locales/es.json';
import fil from './locales/fil.json';
import fr from './locales/fr.json';
import id from './locales/id.json';
import it from './locales/it.json';
import ja from './locales/ja.json';
import ko from './locales/ko.json';
import ptBR from './locales/pt_BR.json';
import ru from './locales/ru.json';
import th from './locales/th.json';
import vi from './locales/vi.json';
import zhCN from './locales/zh_CN.json';
import zhTW from './locales/zh_TW.json';

/**
 * Runtime translations. The browser's own chrome.i18n cannot switch language
 * without a browser restart, so the UI uses these dictionaries instead and
 * follows the language picked in Settings live. `_locales/` only carries the
 * extension's name and descriptions for the store and browser menus.
 *
 * Plural forms use CLDR categories as key suffixes: `files_one`,
 * `files_other`, and `_few` / `_many` where a language needs them.
 */

type Dictionary = Record<string, string>;
type PluralSuffix = 'zero' | 'one' | 'two' | 'few' | 'many' | 'other';
type BaseKey<K> = K extends `${infer B}_${PluralSuffix}` ? B : K;
export type MessageKey = BaseKey<keyof typeof en>;
export type Params = Record<string, string | number>;

export const DICTIONARIES: Record<Locale, Dictionary> = {
  en,
  ja,
  ko,
  zh_CN: zhCN,
  es,
  pt_BR: ptBR,
  ru,
  de,
  fr,
  it,
  fil,
  id,
  vi,
  th,
  zh_TW: zhTW,
};

/** Names of the languages in their own language, for the picker. */
export const LANGUAGE_NAMES: Record<Locale, string> = {
  en: 'English',
  ja: '日本語',
  ko: '한국어',
  zh_CN: '简体中文',
  es: 'Español',
  pt_BR: 'Português (Brasil)',
  ru: 'Русский',
  de: 'Deutsch',
  fr: 'Français',
  it: 'Italiano',
  fil: 'Filipino',
  id: 'Bahasa Indonesia',
  vi: 'Tiếng Việt',
  th: 'ไทย',
  zh_TW: '繁體中文',
};

/** BCP 47 tags for Intl formatting. */
export const BCP47: Record<Locale, string> = {
  en: 'en',
  ja: 'ja',
  ko: 'ko',
  zh_CN: 'zh-CN',
  es: 'es',
  pt_BR: 'pt-BR',
  ru: 'ru',
  de: 'de',
  fr: 'fr',
  it: 'it',
  fil: 'fil',
  id: 'id',
  vi: 'vi',
  // (With the years of the calendar the sites use, and not the Buddhist one.)
  th: 'th-u-ca-gregory',
  zh_TW: 'zh-TW',
};

/** The ids of the tags an add-on can find: the `aiTag.<id>` messages. */
export const TAG_IDS: readonly string[] = Object.keys(en)
  .filter((key) => key.startsWith('aiTag.'))
  .map((key) => key.slice('aiTag.'.length));

/** Whether English has the message (a plain one or its plural forms). */
export function hasMessage(key: string): boolean {
  return key in en || `${key}_other` in en;
}

const pluralRules = new Map<Locale, Intl.PluralRules>();

// Making an Intl formatter is slow (much slower than using one, above all on
// phones) and lists format a number or a date for every row, so each kind is
// made once per language and kept.
const formatters = new Map<
  string,
  Intl.NumberFormat | Intl.DateTimeFormat | Intl.RelativeTimeFormat
>();

function cached<F extends Intl.NumberFormat | Intl.DateTimeFormat | Intl.RelativeTimeFormat>(
  id: string,
  make: () => F,
): F {
  let formatter = formatters.get(id) as F | undefined;
  if (!formatter) {
    formatter = make();
    formatters.set(id, formatter);
  }
  return formatter;
}

const numberFormat = (locale: Locale, digits?: number) =>
  cached(
    `n:${locale}:${digits ?? ''}`,
    () =>
      new Intl.NumberFormat(
        BCP47[locale],
        digits === undefined
          ? undefined
          : { maximumFractionDigits: digits, minimumFractionDigits: digits },
      ),
  );

function pluralOf(locale: Locale, count: number): PluralSuffix {
  let rules = pluralRules.get(locale);
  if (!rules) {
    rules = new Intl.PluralRules(BCP47[locale]);
    pluralRules.set(locale, rules);
  }
  return rules.select(count) as PluralSuffix;
}

function lookup(
  dict: Dictionary,
  locale: Locale,
  key: string,
  params?: Params,
): string | undefined {
  const count = params?.count;
  if (typeof count === 'number') {
    const form = dict[`${key}_${pluralOf(locale, count)}`] ?? dict[`${key}_other`];
    if (form !== undefined) return form;
  }
  return dict[key];
}

export function translate(locale: Locale, key: MessageKey | string, params?: Params): string {
  const template =
    lookup(DICTIONARIES[locale], locale, key, params) ?? lookup(en, 'en', key, params) ?? key;
  if (!params) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) => {
    const value = params[name];
    if (value === undefined) return match;
    return typeof value === 'number' ? numberFormat(locale).format(value) : value;
  });
}

const BYTE_UNITS = ['B', 'KB', 'MB', 'GB', 'TB'] as const;

export function formatBytes(bytes: number, locale: Locale = 'en'): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  const exponent = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), BYTE_UNITS.length - 1);
  const value = bytes / 1024 ** exponent;
  const digits = exponent === 0 || value >= 100 ? 0 : value >= 10 ? 1 : 2;
  return `${numberFormat(locale, digits).format(value)} ${BYTE_UNITS[exponent]}`;
}

export function formatNumber(value: number, locale: Locale = 'en'): string {
  return numberFormat(locale).format(value);
}

export function formatDuration(ms: number, locale: Locale = 'en'): string {
  const total = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const unit = (value: number, u: 'hour' | 'minute' | 'second') =>
    cached(
      `u:${locale}:${u}`,
      () =>
        new Intl.NumberFormat(BCP47[locale], {
          style: 'unit',
          unit: u,
          // Japanese has only the letters of English that short.
          unitDisplay: locale === 'ja' ? 'short' : 'narrow',
        }),
    ).format(value);
  if (h > 0) return `${unit(h, 'hour')} ${unit(m, 'minute')}`;
  if (m > 0) return `${unit(m, 'minute')} ${unit(s, 'second')}`;
  return unit(s, 'second');
}

export function formatRelative(at: number, locale: Locale = 'en', now = Date.now()): string {
  const diff = (at - now) / 1000;
  const abs = Math.abs(diff);
  const rtf = cached(
    `r:${locale}`,
    () => new Intl.RelativeTimeFormat(BCP47[locale], { numeric: 'auto' }),
  );
  if (abs < 45) return rtf.format(Math.round(diff), 'second');
  if (abs < 2700) return rtf.format(Math.round(diff / 60), 'minute');
  if (abs < 64_800) return rtf.format(Math.round(diff / 3600), 'hour');
  if (abs < 2_592_000) return rtf.format(Math.round(diff / 86_400), 'day');
  if (abs < 31_536_000) return rtf.format(Math.round(diff / 2_592_000), 'month');
  return rtf.format(Math.round(diff / 31_536_000), 'year');
}

export function formatDate(
  value: string | number | null,
  locale: Locale = 'en',
  withTime = false,
): string {
  if (value === null || value === '') return '';
  const date =
    typeof value === 'number'
      ? new Date(value)
      : new Date(/[zZ]|[+-]\d\d:?\d\d$/.test(value) ? value : `${value.replace(' ', 'T')}Z`);
  if (Number.isNaN(date.getTime())) return '';
  // A date of the site is the same day for everyone, as in the folder names.
  const timeZone = typeof value === 'number' ? undefined : 'UTC';
  return cached(
    `d:${locale}:${withTime}:${timeZone}`,
    () =>
      new Intl.DateTimeFormat(BCP47[locale], {
        dateStyle: 'medium',
        timeZone,
        ...(withTime ? { timeStyle: 'short' } : {}),
      }),
  ).format(date);
}
