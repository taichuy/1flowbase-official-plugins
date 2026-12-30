import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const MANIFEST_PATH_PATTERN = /^runtime-extensions\/@taichuy\/([^/]+)\/manifest\.yaml$/;
const PROVIDER_PATH_PATTERN = /^runtime-extensions\/@taichuy\/([^/]+)\/(.+)$/;
const OBSERVATION_CONSUMERS = ['openai', 'openai_compatible', 'anthropic', 'gemini', 'deepseek', 'aliyun_bailian', 'chatgpt-codex'];
const SHARED_INPUTS = {
  'sdk/provider-observation': OBSERVATION_CONSUMERS,
  'sdk/chat-protocol': ['deepseek', 'openai', 'openai_compatible'],
};
const sharedRoots = Object.keys(SHARED_INPUTS);

function sharedConsumers(path) {
  if (path.includes('/target/')) return [];
  const root = sharedRoots.find(dir => path.startsWith(`${dir}/`));
  return SHARED_INPUTS[root] ?? [];
}

function affectedByPath(path) {
  return providerPackageInput(path) ? [path.match(PROVIDER_PATH_PATTERN)[1]] : sharedConsumers(path);
}

const NON_PACKAGE_PATH_PATTERN = /^(?:readme|demo|tests|target)\//;

function providerPackageInput(path) {
  const match = path.match(PROVIDER_PATH_PATTERN);
  return match && !NON_PACKAGE_PATH_PATTERN.test(match[2]);
}

export function parseManifestVersion(content) {
  if (!content) {
    return '';
  }
  if (content.trimStart().startsWith('{')) {
    return JSON.parse(content).version || '';
  }

  const match = content.match(/^version:\s*(.+)$/m);
  return match ? match[1].trim() : '';
}

function parseManifestSlotCodes(content) {
  if (content.trimStart().startsWith('{')) {
    return JSON.parse(content).slot_codes ?? null;
  }
  const lines = content.split(/\r?\n/);
  const fieldIndex = lines.findIndex((line) => /^slot_codes:\s*/.test(line));
  if (fieldIndex < 0) return null;

  const inline = lines[fieldIndex].replace(/^slot_codes:\s*/, '').trim();
  if (inline.startsWith('[') && inline.endsWith(']')) {
    return inline
      .slice(1, -1)
      .split(',')
      .map((value) => value.trim())
      .filter(Boolean);
  }

  const values = [];
  for (const line of lines.slice(fieldIndex + 1)) {
    const match = line.match(/^\s{2}-\s+(.+?)\s*$/);
    if (!match) break;
    values.push(match[1]);
  }
  return values;
}

function hasBoundOperation(managed) {
  const contributions = managed?.module?.contributions;
  const bindings = managed?.execution_bindings;
  return Array.isArray(contributions) && Array.isArray(bindings)
    && contributions.some(contribution => contribution.point_id === '1flowbase.managed-service.operation'
      && typeof contribution.contribution_id === 'string'
      && bindings.some(binding => binding.contribution_id === contribution.contribution_id));
}

// Generated manifests use one JSON-valued operation per YAML list item.
export function compactServiceFields(content) {
  const profiles = content.match(/^permission_profiles: (.*)$/m);
  if (!profiles) return null;
  const service = content.split(/^managed_service: *\r?$/m)[1]?.split(/^[^\s]/m)[0];
  const rows = service?.match(/^  operations: *\r?\n((?:    - .*\r?\n?)+)/m);
  return {
    permission_profiles: JSON.parse(profiles[1]),
    managed_service: { operations: rows ? rows[1].trimEnd().split(/\r?\n/).map(row => JSON.parse(row.slice(6))) : [] },
  };
}

function hasCompactOperations(managed, profiles, operations) {
  return Boolean(managed?.module?.module_id && Array.isArray(operations) && operations.length
    && operations.every(op => {
      const grants = profiles?.[op.permission_profile];
      return op.interface_id && !Object.hasOwn(op, 'contribution_id') && typeof op.handler === 'string'
        && op.handler.trim() && Array.isArray(grants) && grants.includes('service.execute');
    }));
}

export function hasManagedServiceOperations(content) {
  if (content.trimStart().startsWith('{')) {
    const manifest = JSON.parse(content);
    if (manifest.manifest_version !== 2 || manifest.consumption_kind !== 'runtime_extension') return false;
    return hasBoundOperation(manifest.managed)
      || hasCompactOperations(manifest.managed, manifest.permission_profiles, manifest.managed_service?.operations);
  }
  if (!/^manifest_version:\s*2\s*$/m.test(content)
      || !/^consumption_kind:\s*runtime_extension\s*$/m.test(content)) return false;
  const lines = content.split(/\r?\n/);
  const inline = content.match(/^managed:[ \t]*(\{.*\})[ \t]*$/m);
  if (inline) {
    const managed = JSON.parse(inline[1]);
    const compact = compactServiceFields(content);
    if (!compact) return hasBoundOperation(managed);
    return hasCompactOperations(managed, compact.permission_profiles, compact.managed_service.operations);
  }
  const start = lines.findIndex(line => /^managed:\s*$/.test(line));
  if (start < 0) return false;
  const block = [];
  for (const line of lines.slice(start + 1)) {
    if (line.trim() && !/^\s/.test(line)) break;
    block.push(line);
  }
  // Match only the owned managed block; a settings/API declaration elsewhere
  // does not establish an executable managed-service contribution.
  const managed = block.join('\n');
  const module = managed.split(/^  execution_bindings:\s*$/m)[0];
  const bindings = managed.split(/^  execution_bindings:\s*$/m)[1] ?? '';
  const bindingIds = new Set([...bindings.matchAll(/^    - contribution_id:\s*(\S+)\s*$/gm)].map(match => match[1]));
  return /^  module:\s*$/m.test(module) && /^    contributions:\s*$/m.test(module)
    && module.split(/^      - contribution_id:\s*/m).slice(1).some(contribution => {
      const id = contribution.split(/\r?\n/, 1)[0].trim();
      return bindingIds.has(id) && /^        point_id:\s*1flowbase\.managed-service\.operation\s*$/m.test(contribution);
    });
}

function isPublishableRuntimeManifest(content) {
  if (hasManagedServiceOperations(content)) return true;
  // Managed notification and authentication contributors are runtime extensions without a provider slot.
  // Their existing managed binding, rather than a synthetic model-provider slot,
  // supplies the execution contract.
  const manifest = content.trimStart().startsWith('{') ? JSON.parse(content) : null;
  if (manifest?.manifest_version === 2
      && manifest.consumption_kind === 'runtime_extension'
      && [manifest.notification_types, manifest.authentication_providers]
        .some(items => Array.isArray(items) && items.length > 0)
      && manifest.managed && typeof manifest.managed === 'object') {
    return true;
  }
  if (/^manifest_version:\s*2\s*$/m.test(content)
      && /^consumption_kind:\s*runtime_extension\s*$/m.test(content)
      && /^(?:notification_types|authentication_providers):\s*\n\s+-\s/m.test(content)
      && /^managed:\s*$/m.test(content)) {
    return true;
  }
  const slotCodes = parseManifestSlotCodes(content);
  return slotCodes === null || slotCodes.some((slotCode) =>
    ['model_provider', 'network_egress_provider', 'provider_distribution_rule'].includes(slotCode)
  );
}

export function detectVersionReleases(changes) {
  const affectedProviders = new Set(changes.flatMap(({ path }) => affectedByPath(path)));
  const manifestChanges = new Map(
    changes.flatMap((change) => {
      const match = change.path.match(MANIFEST_PATH_PATTERN);
      return match ? [[match[1], change]] : [];
    })
  );

  return [...affectedProviders]
    .flatMap((providerCode) => {
      const { beforeContent = '', afterContent = '' } =
        manifestChanges.get(providerCode) ?? {};
      const previousVersion = parseManifestVersion(beforeContent);
      const nextVersion = parseManifestVersion(afterContent);

      if (!nextVersion) {
        if (changes.some(({ path }) => sharedConsumers(path).includes(providerCode))) {
          throw new Error(`provider_version_bump_required: shared source changed without manifest version for ${providerCode}`);
        }
        return [];
      }
      if (!isPublishableRuntimeManifest(afterContent)) {
        return [];
      }
      if (previousVersion === nextVersion) {
        throw new Error(
          `provider_version_bump_required: ${providerCode} changed without updating manifest version ${nextVersion}`
        );
      }

      return [
        {
          plugin_dir: `runtime-extensions/@taichuy/${providerCode}`,
          provider_code: providerCode,
          release_tag: `${providerCode}-v${nextVersion}`,
          version: nextVersion,
        },
      ];
    })
    .sort((left, right) => left.provider_code.localeCompare(right.provider_code));
}

function runGit(args, options = {}) {
  return execFileSync('git', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], ...options }).trim();
}

function resolveCommit(ref) {
  if (!ref || /^0+$/.test(ref)) return '';
  try {
    return runGit(['rev-parse', '--verify', '--quiet', `${ref}^{commit}`]);
  } catch (error) {
    // Quiet rev-parse uses status 1 for a missing ref; Git/process failures are not absence.
    if (error.status === 1) return '';
    throw error;
  }
}

function listChangedProviderPaths(baseRef, headRef) {
  if (resolveCommit(baseRef)) {
    const output = runGit([
      'diff',
      '--name-only',
      '--diff-filter=ACMRTD',
      baseRef,
      headRef,
      '--',
      'runtime-extensions/@taichuy',
      ...sharedRoots,
    ]);

    return output ? output.split('\n').filter(Boolean) : [];
  }

  const output = runGit([
    'ls-tree',
    '-r',
    '--name-only',
    headRef,
    '--',
    'runtime-extensions/@taichuy',
    ...sharedRoots,
  ]);
  return output
    .split('\n')
    .filter((path) => affectedByPath(path).length > 0);
}

function readFileAtRef(ref, path) {
  const commit = resolveCommit(ref);
  if (!commit) return '';

  // Only an absent tree entry means a missing file. Never swallow an object read failure.
  const entry = runGit(['ls-tree', '-z', commit, '--', path]);
  if (!entry) return '';
  const blob = entry.match(/^\d+ blob ([a-f0-9]+)\t/);
  if (!blob) throw new Error(`Expected manifest blob at ${commit}:${path}`);

  // Size and read the same immutable object, in bytes, without an arbitrary capacity limit.
  const size = Number(runGit(['cat-file', '-s', blob[1]]));
  return runGit(['cat-file', 'blob', blob[1]], { maxBuffer: size + 1 });
}

export function detectVersionReleasesBetweenRefs(baseRef, headRef) {
  const changedPaths = listChangedProviderPaths(baseRef, headRef);
  const providerCodes = new Set(changedPaths.flatMap(affectedByPath));
  const manifestChanges = [...providerCodes].map((providerCode) => {
    const path = `runtime-extensions/@taichuy/${providerCode}/manifest.yaml`;
    return {
      path,
      beforeContent: readFileAtRef(baseRef, path),
      afterContent: readFileAtRef(headRef, path),
    };
  });

  return detectVersionReleases([
    ...changedPaths.map((path) => ({ path })),
    ...manifestChanges,
  ]);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const baseRef = process.argv[2];
  const headRef = process.argv[3];

  if (!headRef) {
    throw new Error(
      'Usage: node scripts/detect-version-releases.mjs <base-ref-or-empty> <head-ref>'
    );
  }

  const releases = detectVersionReleasesBetweenRefs(baseRef, headRef);
  process.stdout.write(`${JSON.stringify({ include: releases })}\n`);
}
