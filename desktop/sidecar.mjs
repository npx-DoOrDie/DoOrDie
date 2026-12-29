// Puts the command line program where the bundler looks for it: node sidecar.mjs [TARGET]
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync } from 'node:fs';
import { join } from 'node:path';

const root = join(import.meta.dirname, '..');
const host = execFileSync('rustc', ['--print', 'host-tuple'], { cwd: root, encoding: 'utf8' }).trim();
const target = process.argv[2] ?? host;
const suffix = target.includes('windows') ? '.exe' : '';
execFileSync('cargo', ['build', '--release', '--locked', '--target', target], { cwd: root, stdio: 'inherit' });
const output = join(import.meta.dirname, 'binaries');
mkdirSync(output, { recursive: true });
copyFileSync(
  join(process.env.CARGO_TARGET_DIR ?? join(root, 'target'), target, 'release', `doordie${suffix}`),
  join(output, `doordie-${target}${suffix}`),
);
