import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { brokenFonts, checkFonts } from './check-fonts.mjs';

test('a percentage stretch in a font shorthand is found', () => {
  // The rule that once put the live landing page into Times.
  const live = 'font:400 96% 1.0625rem/1.55 Anybody Variable,system-ui,sans-serif';
  assert.deepEqual(brokenFonts(`body{margin:0;${live};overflow-x:clip}`), [live]);
  for (const value of ['75% 1rem a', '75% clamp(1rem,2vw,2rem) a', '75% bold 1rem a', '75% large a']) {
    assert.equal(brokenFonts(`p{font:${value}}`).length, 1, value);
  }
});

test('valid fonts pass', () => {
  for (const css of [
    'p{font:400 1rem/1.5 a;font-stretch:75%}',
    'p{font:condensed 1rem a}',
    'p{font:75% a}',
    'p{font:bold 75%/1.5 a,b}',
    'p{font:inherit}',
    'p{font:400 1rem/150% a}',
    '@font-face{font-stretch:50% 150%}',
    ':root{--font:75% 1rem}'
  ]) {
    assert.deepEqual(brokenFonts(css), [], css);
  }
});

test('a build with such a font in a file or a page fails', (t) => {
  const dist = mkdtempSync(path.join(tmpdir(), 'docs-fonts-'));
  t.after(() => rmSync(dist, { recursive: true, force: true }));
  writeFileSync(path.join(dist, 'index.html'), '<p>font: 96% 1rem a</p><style>p{font:1rem a}</style>');
  checkFonts(dist);
  writeFileSync(path.join(dist, 'page.html'), '<style>p{font:96% 1rem a}</style>');
  assert.throws(() => checkFonts(dist), /page\.html: font:96% 1rem a/);
  writeFileSync(path.join(dist, 'page.html'), '');
  writeFileSync(path.join(dist, 'site.css'), 'p{font:96% 1rem a}');
  assert.throws(() => checkFonts(dist), /site\.css: font:96% 1rem a/);
});
