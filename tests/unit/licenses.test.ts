import { expect, test } from 'vitest';
import { expression } from '../../scripts/license-rules.mjs';

test('a choice of licenses takes one that fits', () => {
  expect(expression('MIT')).toEqual(['MIT']);
  expect(expression('Apache-2.0 OR MIT')).toEqual(['MIT']);
  expect(expression('MIT/Apache-2.0')).toEqual(['MIT']);
  expect(expression('GPL-3.0 OR Apache-2.0 WITH LLVM-exception')).toEqual(['Apache-2.0']);
});

test('all licenses joined by AND are taken', () => {
  expect(expression('(MIT OR Apache-2.0) AND Unicode-3.0')).toEqual(['MIT', 'Unicode-3.0']);
});

test('an unfitting, unknown or broken license is refused', () => {
  for (const text of ['GPL-3.0', 'MIT AND LGPL-2.1', 'SEE LICENSE IN x', '', 'MIT )'])
    expect(expression(text)).toBeNull();
});
