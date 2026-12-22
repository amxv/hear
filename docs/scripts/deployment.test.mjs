import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const docsRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

test('committed Vercel config disables quota-consuming Git auto-deployments', () => {
  const config = JSON.parse(readFileSync(path.join(docsRoot, 'vercel.json'), 'utf8'));
  assert.equal(config.git.deploymentEnabled, false);
  assert.equal(Object.hasOwn(config, 'ignoreCommand'), false);
});

test('GitHub Docs workflow triggers only for docs changes on main', () => {
  const workflow = readFileSync(path.join(docsRoot, '../.github/workflows/docs.yml'), 'utf8');
  assert.match(workflow, /branches:\s*\[main\]/);
  assert.match(workflow, /paths:[\s\S]*?['"]docs\/\*\*['"]/);
  assert.doesNotMatch(workflow, /^\s+-\s+["']?\.github\/workflows\//m);
  assert.match(workflow, /vercel(?:@latest)? deploy --prebuilt --prod/);
  assert.match(workflow, /VERCEL_TOKEN/);
  assert.match(workflow, /VERCEL_ORG_ID/);
  assert.match(workflow, /VERCEL_PROJECT_ID/);
  assert.match(workflow, /vars\.VERCEL_ORG_ID/);
  assert.match(workflow, /vars\.VERCEL_PROJECT_ID/);
  assert.match(workflow, /secrets\.VERCEL_TOKEN/);
  assert.match(workflow, /bun run build/);
  assert.match(workflow, /prepare-prebuilt\.mjs/);
  assert.match(workflow, /vercel@latest deploy --prebuilt --prod/);
  // Vercel's project Root Directory is docs/. Deploying from docs/ resolves
  // docs/docs, and --prebuilt needs the bundle at the deploy cwd's .vercel/.
  const deploy = workflow.split('      - name: Deploy production docs to Vercel\n')[1];
  assert.ok(deploy, 'production deployment step must exist');
  assert.match(workflow, /working-directory: docs/);
  assert.match(deploy, /^        working-directory: \.$/m);
  assert.match(deploy, /test -f docs\/\.vercel\/output\/config\.json/);
  assert.match(deploy, /cp -R docs\/\.vercel\/output \.vercel\/output/);
  assert.match(deploy, /test -f \.vercel\/output\/config\.json/);
});
