import { readFileSync, readdirSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

// The minifier merges `font-stretch: 96%` into a `font` shorthand beside it. The
// shorthand takes only keywords such as `condensed`, so browsers drop the whole
// declaration, with the family and its fallbacks. In a shorthand a percentage can
// only be the size, so one with another size or a weight after it is that mistake.
const STRETCH = /(?:^|\s)[\d.]+%\s+(?:[\d.]|[a-z-]+\(|(?:xx?-|xxx-)?(?:small|large)\b|medium\b|smaller\b|larger\b|normal\b|bold|italic\b|oblique\b|small-caps\b)/i;

/** The `font` shorthands in a style sheet that browsers drop for a percentage stretch. */
export function brokenFonts(css) {
  const declarations = css.replace(/\/\*[\s\S]*?\*\//g, '').matchAll(/(?<![\w-])font\s*:([^;{}]*)/gi);
  return [...declarations].filter(([, value]) => STRETCH.test(value)).map(([declaration]) => declaration.trim());
}

/** Fails when a built page would lose its fonts. */
export function checkFonts(directory) {
  const broken = [];
  for (const name of readdirSync(directory, { recursive: true })) {
    if (!/\.(css|html)$/.test(name)) continue;
    const text = readFileSync(path.join(directory, name), 'utf8');
    const sheets = name.endsWith('.css') ? [text] : [...text.matchAll(/<style\b[^>]*>([\s\S]*?)<\/style>/gi)].map((match) => match[1]);
    for (const declaration of sheets.flatMap(brokenFonts)) broken.push(`${name}: ${declaration}`);
  }
  if (broken.length > 0) {
    throw new Error(`Browsers ignore these font declarations. Write the longhands instead of \`font\` beside \`font-stretch\`:\n${broken.join('\n')}`);
  }
}

/** Runs the check at the end of every production build. */
export function fontCheck() {
  return {
    name: 'hear:font-check',
    hooks: {
      'astro:build:done': ({ dir }) => checkFonts(fileURLToPath(dir))
    }
  };
}
