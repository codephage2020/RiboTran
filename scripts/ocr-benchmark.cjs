// Run the packaged OCR via its public CLI. Use --measure for calibration.
'use strict';
const {spawnSync} = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {performance} = require('node:perf_hooks');

const root = fs.realpathSync(path.resolve(__dirname, '..'));
const usage = 'node scripts/ocr-benchmark.cjs --app PATH [--service default|rapid|system | --compare] [--fixtures DIR] [--output DIR] [--measure] [--diagnostics]';
const compact = text => text.normalize('NFKC').replace(/\p{White_Space}/gu, '');
const ascii = text => text.replace(/[^\x20-\x7e]/g, c => '\\u' + c.charCodeAt(0).toString(16).padStart(4, '0'));
const object = value => value !== null && typeof value === 'object' && !Array.isArray(value);
function requireValid(ok, message) {
  if (!ok) throw new Error(message);
}

function options(args) {
  const result = {};
  for (let i = 0; i < args.length; i++) {
    const flag = args[i];
    requireValid(['--app', '--service', '--compare', '--fixtures', '--output', '--measure', '--diagnostics'].includes(flag), usage);
    const key = flag.slice(2);
    requireValid(!Object.hasOwn(result, key), 'Duplicate ' + flag);
    if (key === 'measure' || key === 'diagnostics' || key === 'compare') result[key] = true;
    else {
      const value = args[++i];
      requireValid(value?.trim() && !value.startsWith('-'), 'Missing value for ' + flag);
      result[key] = key === 'service' ? value : path.resolve(value);
    }
  }
  requireValid(result.app, usage);
  requireValid(!result.compare || !(result.measure || result.fixtures || result.service), usage);
  result.service ??= 'default';
  requireValid(['default', 'rapid', 'system'].includes(result.service), usage);
  requireValid(!result.diagnostics || !result.fixtures, 'Diagnostics are for public repository fixtures only');
  result.fixtures ??= path.join(root, 'tests', 'ocr');
  return result;
}

// Levenshtein over Unicode code points. Insertions can push CER above 1.
function errors(reference, actual) {
  const a = [...reference], b = [...actual];
  const row = Uint32Array.from({length: b.length + 1}, (_, j) => j);
  for (let i = 1; i <= a.length; i++) {
    let diagonal = row[0];
    row[0] = i;
    for (let j = 1; j <= b.length; j++) {
      const up = row[j];
      row[j] = Math.min(row[j - 1] + 1, up + 1, diagonal + Number(a[i - 1] !== b[j - 1]));
      diagonal = up;
    }
  }
  const edits = row[b.length];
  return {expected: a.length, actual: b.length, edits, cer: edits / a.length};
}

// Ignore whitespace inside a match. At its ends retain the original token
// boundaries so 12.30 cannot pass as part of 112.30, 12.300 or 12.30-9.
function indexText(value, tabular) {
  // In a table a currency symbol in the next cell belongs to that cell.
  const raw = (tabular ? value.replaceAll('\t', '\n') : value).normalize('NFKC');
  const offsets = [];
  for (let i = 0; i < raw.length; i++) {
    if (!/\p{White_Space}/u.test(raw[i])) offsets.push(i);
  }
  const text = compact(raw);
  return key => {
    const found = [];
    const amount = /^(?:\p{Sc}|[A-Z]{3})?\p{N}+(?:[.,]\p{N}+)*$/u.test(key);
    for (let i = text.indexOf(key); i >= 0; i = text.indexOf(key, i + 1)) {
      const end = i + key.length;
      const left = raw.slice(0, offsets[i]), right = raw.slice(offsets[end - 1] + 1);
      if (/^[\p{Script=Latin}\p{N}\p{Sc}_]/u.test(key) && /[\p{Script=Latin}\p{N}_][-_/+.@]?$/u.test(left)) continue;
      if (/[\p{Script=Latin}\p{N}_%]$/u.test(key) && /^[-_/+.@]?[\p{Script=Latin}\p{N}_]/u.test(right)) continue;
      // Windows may also separate punctuation from its adjacent digits.
      if (/^[\p{Sc}\p{N}]/u.test(key) && /(?:[\p{Sc}+\-−]|\p{N}[ \t]*[.,:])[ \t]*$/u.test(left)) continue;
      if (/\p{N}$/u.test(key) && /^[ \t]*(?:[.,:][ \t]*\p{N}|[%\p{Sc}])/u.test(right)) continue;
      // A space can split digits inside one OCR token. Do not accept just
      // its prefix/suffix. Tabs and line breaks still separate fields.
      if (/^\p{N}/u.test(key) && /\p{N}\p{Zs}+$/u.test(left)) continue;
      if (/\p{N}$/u.test(key) && /^\p{Zs}*(?:[-_/+]\p{Zs}*)?\p{N}/u.test(right)) continue;
      if (amount && (/[-+−][ \t]*$/u.test(left) || /^[ \t]*[-−]/u.test(right) ||
        (/\([ \t]*$/u.test(left) && /^[ \t]*\)/u.test(right)))) continue;
      found.push(i);
    }
    return found;
  };
}

function fields(find, values, rowHits, reference, anchors = []) {
  // Critical fields can be listed in any order, and some cover entire
  // rows. Constrain each occurrence to its position relative to unambiguous
  // anchors and other fields in the reference, ignoring overlapping spans.
  function unique(items) {
    const matches = [];
    for (const key of new Set(items.map(compact))) {
      const source = reference(key), actual = find(key);
      if (source.length === 1 && actual.length === 1) {
        matches.push({start: source[0], at: actual[0], length: key.length});
      }
    }
    return matches;
  }
  function aligned({start, at, length}, marks) {
    return marks.every(mark => {
      if (mark.start + mark.length <= start) return mark.at + mark.length <= at;
      if (start + length <= mark.start) return at + length <= mark.at;
      return true;
    });
  }
  // A value already on the wrong side of a label must not invalidate
  // correctly positioned values between that label and its destination.
  const labels = reference ? unique(anchors) : [];
  const landmarks = reference ? labels.concat(unique(values).filter(m => aligned(m, labels))) : [];
  const next = new Map(), occurrences = new Map();
  const missing = values.filter(value => {
    const key = compact(value);
    // A whole-row critical field must also have its own cell boundaries.
    if (rowHits?.has(key)) {
      const remaining = rowHits.get(key);
      if (remaining) rowHits.set(key, remaining - 1);
      return !remaining;
    }
    const occurrence = occurrences.get(key) ?? 0;
    occurrences.set(key, occurrence + 1);
    const start = reference?.(key)[occurrence];
    const position = find(key).find(at => at >= (next.get(key) ?? 0) &&
      aligned({start, at, length: key.length}, landmarks));
    if (position === undefined) return true;
    next.set(key, position + key.length);
    return false;
  });
  return {hits: values.length - missing.length, total: values.length, missing};
}

// Explicit tabs in the reference opt into structural checks. Compare rows
// in reading order, retaining empty cells and normalizing inside each cell.
function tableRows(lines) {
  return lines.flatMap((line, i) => line.includes('\t')
    ? [{line: i + 1, cells: line.split('\t').map(compact)}] : []);
}

function tableScore(expected, text, rowHits) {
  if (!expected.length) return;
  const actual = tableRows(text.split(/\r\n|[\r\n\v\f\u0085\u2028\u2029]/u));
  const mismatches = [];
  let hits = 0, matchedCells = 0, totalCells = 0, actualCells = 0;
  for (let i = 0; i < Math.max(expected.length, actual.length); i++) {
    const source = expected[i]?.cells ?? [], target = actual[i]?.cells ?? [];
    const columns = [];
    totalCells += source.length;
    actualCells += target.length;
    for (let j = 0; j < Math.max(source.length, target.length); j++) {
      if (source[j] === target[j]) matchedCells++;
      else columns.push(j + 1);
    }
    const split = i > 0 && !!expected[i] && !!actual[i] &&
      (expected[i].line === expected[i - 1].line + 1) !== (actual[i].line === actual[i - 1].line + 1);
    const ok = !columns.length && !split;
    if (ok) hits++;
    else mismatches.push({row: i + 1, expected: source.length, actual: target.length, columns, split});
    const key = source.join('');
    if (source.length) rowHits.set(key, (rowHits.get(key) ?? 0) + Number(ok));
  }
  return {hits, total: expected.length, actual: actual.length, matchedCells, totalCells, actualCells, mismatches};
}

// tails[k] is the earliest end of any ordered, non-overlapping k-anchor
// match so far. Descending updates give each expected anchor at most one hit.
function order(find, anchors) {
  const tails = [0], missing = [], repeated = [];
  for (const value of anchors) {
    const key = compact(value), positions = find(key);
    if (!positions.length) missing.push(value);
    if (positions.length > 1) repeated.push(value);
    for (let k = tails.length; k > 0; k--) {
      const start = positions.find(i => i >= tails[k - 1]);
      if (start !== undefined) tails[k] = Math.min(tails[k] ?? Infinity, start + key.length);
    }
  }
  const hits = tails.length - 1;
  return {hits, total: anchors.length, missing, repeated, outOfOrder: anchors.length - missing.length - hits};
}

function validate(fixture) {
  requireValid(object(fixture) && Object.keys(fixture).every(k =>
    ['image', 'lines', 'anchors', 'critical', 'limits'].includes(k)), 'Invalid fixture keys');
  const {image, lines, anchors, critical, limits} = fixture;
  requireValid(typeof image === 'string' && /\.(png|jpe?g)$/i.test(image) &&
    !/[\\:\0]/.test(image) && !image.split('/').some(s => !s || s === '..' || s === '.'),
    'Expected a repository-relative PNG or JPEG path');
  for (const key of ['lines', 'anchors', 'critical']) {
    const items = fixture[key];
    requireValid(Array.isArray(items) && items.length && items.every(item =>
      typeof item === 'string' && compact(item) && !/[\r\n\v\f\u0085\u2028\u2029\0]/u.test(item)), 'Invalid ' + key);
  }
  const find = indexText(lines.join('\n'), lines.some(line => line.includes('\t')));
  const reference = order(find, anchors);
  requireValid(reference.hits === anchors.length && !reference.repeated.length &&
    new Set(anchors.map(compact)).size === anchors.length,
    'Expected unique, non-overlapping anchors in reading order. Check ' +
      JSON.stringify([...reference.missing, ...reference.repeated]));
  const missing = fields(find, critical).missing;
  requireValid(!missing.length, 'Missing critical fields in reference: ' + JSON.stringify(missing));
  if (limits !== undefined) {
    requireValid(object(limits) && Object.keys(limits).length, 'Empty limits');
    for (const [platform, thresholds] of Object.entries(limits)) {
      requireValid(['win32', 'darwin'].includes(platform) && object(thresholds) &&
        Object.keys(thresholds).length === 3 &&
        ['maxCer', 'minOrder', 'minCritical'].every(k => Number.isFinite(thresholds[k]) &&
          thresholds[k] >= 0 && thresholds[k] <= 1), 'Invalid limits for ' + platform);
    }
  }
  return find;
}

function score(fixture, actual) {
  const reference = validate(fixture);
  const expected = fixture.lines.join('\n');
  const rows = tableRows(fixture.lines), rowHits = new Map();
  const table = tableScore(rows, actual, rowHits);
  const find = indexText(actual, !!table);
  return {
    ...errors(compact(expected), compact(actual)),
    strict: errors(expected.normalize('NFKC'), actual.normalize('NFKC')),
    order: order(find, fixture.anchors),
    critical: fields(find, fixture.critical, rowHits, reference, fixture.anchors),
    table,
  };
}

function load(fixtures) {
  const files = fs.readdirSync(fixtures).filter(name => /\.json$/i.test(name)).sort();
  requireValid(files.length, 'No OCR fixtures found');
  return files.map(name => {
    try {
      const file = path.join(fixtures, name);
      requireValid(fs.lstatSync(file).isFile(), 'Expected a regular file');
      const fixture = JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(fs.readFileSync(file)));
      validate(fixture);
      const image = path.join(root, fixture.image);
      const relative = path.relative(root, fs.realpathSync(image));
      requireValid(!relative.startsWith('..' + path.sep) && !path.isAbsolute(relative) &&
        fs.lstatSync(image).isFile() && fs.statSync(image).size > 0, 'Invalid image');
      return {id: name.slice(0, -5), fixture, image};
    } catch (error) {
      throw new Error(name + ' ' + (error.code ?? error.message));
    }
  });
}

function profile(home, service) {
  // Exercise a real first run with no settings or user model files. Explicit
  // services also cover an old profile with a saved system preference.
  if (service !== 'default') {
    const config = path.join(home, 'RiboTran');
    fs.mkdirSync(config);
    fs.writeFileSync(path.join(config, 'config.json'), JSON.stringify({
      local_only: true, recognize_service: 'system', model: {auth: 'none'}, services: [],
      server_enabled: false, check_updates: false, launch_at_login: false,
      clipboard_monitor: false, selection_bar: false,
    }));
  }
  // Build an allowlist. Vision needs the system Core Foundation home, so
  // leave CFFIXED_USER_HOME unset as in test-desktop.py.
  const env = {HOME: home, TMPDIR: home, TEMP: home, TMP: home, RIBOTRAN_CONFIG_DIR: home};
  if (process.platform === 'win32') {
    for (const key of ['SystemRoot', 'SystemDrive', 'WINDIR', 'ProgramData', 'ProgramFiles',
      'ProgramFiles(x86)', 'ProgramW6432', 'PROCESSOR_ARCHITECTURE']) {
      if (process.env[key]) env[key] = process.env[key];
    }
    env.USERPROFILE = home;
    env.LOCALAPPDATA = path.join(home, 'Local');
    env.APPDATA = path.join(home, 'Roaming');
    fs.mkdirSync(env.LOCALAPPDATA);
    fs.mkdirSync(env.APPDATA);
    env.PATH = path.join(env.SystemRoot, 'System32');
  } else {
    env.PATH = '/usr/bin:/bin';
    env.LANG = 'en_US.UTF-8';
  }
  return env;
}

function recognize(app, image, env, service) {
  const choice = service === 'default' ? [] : ['--service', service];
  const result = spawnSync(app, ['--json', 'ocr', '--local-only', ...choice, image], {
    cwd: env.HOME, env, windowsHide: true, timeout: 240000, killSignal: 'SIGKILL', maxBuffer: 16 * 1024 * 1024,
  });
  if (result.error) return {error: result.error.code ?? 'spawn failed'};
  if (result.status !== 0) return {error: 'exit=' + (result.signal ?? result.status)};
  try {
    const body = JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(result.stdout));
    if (object(body) && typeof body.text === 'string' && !('error' in body)) return {text: body.text};
  } catch {}
  return {error: 'invalid OCR response'};
}

function verifyFreshProfile(app, env) {
  const result = spawnSync(app, ['--json', 'services', '--local-only'], {
    cwd: env.HOME, env, windowsHide: true, timeout: 30000, maxBuffer: 1024 * 1024,
  });
  requireValid(result.status === 0, 'Unable to read the offline service catalog');
  const services = JSON.parse(new TextDecoder('utf-8', {fatal: true}).decode(result.stdout));
  const selected = services.ocr?.filter(s => s.default);
  requireValid(selected?.length === 1 && selected[0].local && selected[0].id === 'rapid',
    'A new installation must select bundled Rapid OCR');
  requireValid(services.ocr.some(s => s.id === 'system' && s.local),
    'System OCR must remain available');
  console.log('Verified fresh default Rapid OCR and native service availability');
}

function evaluate(fixture, response, limits, measure) {
  const text = response.error ? '' : response.text;
  const result = score(fixture, text);
  const error = response.error || (!compact(text) && 'empty OCR response');
  const missed = [];
  if (result.table?.mismatches.length) missed.push('table');
  if (limits) {
    if (result.cer > limits.maxCer) missed.push('CER');
    if (result.order.hits / result.order.total < limits.minOrder) missed.push('order');
    if (result.critical.hits / result.critical.total < limits.minCritical) missed.push('critical');
  }
  if (!limits && !measure) missed.push('limits');
  const status = error ? 'ERROR' : measure ? 'MEASURE' : missed.length ? 'FAIL' : 'PASS';
  return {...result, status, limits, missed, error: error || undefined};
}

function run({app, service, output, measure, diagnostics}, cases) {
  requireValid(fs.statSync(app).isFile(), '--app must be an executable file');
  fs.accessSync(app, fs.constants.X_OK);
  if (output) {
    fs.mkdirSync(output, {recursive: true});
    requireValid(!fs.readdirSync(output).length, 'Choose an empty output directory');
  }
  function save(file, value) {
    if (output) fs.writeFileSync(path.join(output, file),
      typeof value === 'string' ? value : JSON.stringify(value, null, 2) + '\n', {flag: 'wx'});
  }
  console.log('OCR service=' + service + ' platform=' + process.platform + ' | Unicode CER = edits / reference code points. ' +
    'NFKC, remove whitespace only. Strict CER retains whitespace. Order uses longest ordered anchor match. ' +
    'Tabbed reference rows require exact row and cell matches.');
  const home = fs.mkdtempSync(path.join(os.tmpdir(), 'ribotran-ocr-'));
  const results = [];
  try {
    const env = profile(home, service);
    if (service === 'default' && !measure) verifyFreshProfile(app, env);
    for (const {id, fixture, image} of cases) {
      const start = performance.now();
      const response = recognize(app, image, env, service);
      const ms = Math.round(performance.now() - start);
      const result = {id, image: fixture.image, ms,
        ...evaluate(fixture, response, fixture.limits?.[process.platform], measure)};
      results.push(result);
      const {status, cer, strict, order, critical, table, actual, expected, error, missed} = result;
      console.log(ascii([status, id, ms + 'ms', 'chars=' + actual + '/' + expected,
        'CER=' + cer.toFixed(4), 'strict=' + strict.cer.toFixed(4), 'order=' + order.hits + '/' + order.total,
        'critical=' + critical.hits + '/' + critical.total, 'outOfOrder=' + order.outOfOrder,
        ...(table ? ['rows=' + table.hits + '/' + table.total, 'actualRows=' + table.actual,
          'cells=' + table.matchedCells + '/' + table.totalCells, 'actualCells=' + table.actualCells,
          'tableMismatches=' + JSON.stringify(table.mismatches)] : []),
        'missingAnchors=' + JSON.stringify(order.missing),
        'repeatedAnchors=' + JSON.stringify(order.repeated), 'missingCritical=' + JSON.stringify(critical.missing),
        error || (missed.length ? 'below=' + missed.join(',') : '')].join(' ').trim()));
      if (diagnostics && response.text) {
        // Preserve reading order and tabs when the runner console is the only
        // output available. Keep control characters out of workflow commands.
        const encoded = ascii(JSON.stringify(response.text));
        for (let i = 0; i < encoded.length; i += 2048) {
          console.log('OCR text ' + id + ' ' + (i / 2048) + ' ' + encoded.slice(i, i + 2048));
        }
      }
      save(id + '.actual.txt', response.text ?? '');
      save(id + '.expected.txt', fixture.lines.join('\n'));
      save(id + '.result.json', result);
    }
  } finally {
    fs.rmSync(home, {recursive: true, force: true, maxRetries: 3});
  }
  const failed = results.filter(r => ['ERROR', 'FAIL'].includes(r.status)).length;
  const measured = results.filter(r => r.status === 'MEASURE').length;
  console.log('Cases=' + results.length + ' passed=' + results.filter(r => r.status === 'PASS').length +
    ' measured=' + measured + ' failed=' + failed);
  const summary = {platform: process.platform, service, failed, measured, results};
  save('summary.json', summary);
  return summary;
}

function checked(summary, expected) {
  const {platform, service, measured, failed, results} = summary;
  requireValid(platform === process.platform && ['system', 'default'].includes(service) &&
    measured === 0 && results.length === expected.length &&
    results.every((r, i) => r.id === expected[i] && r.limits && ['PASS', 'FAIL', 'ERROR'].includes(r.status)) &&
    failed === results.filter(r => r.status !== 'PASS').length, 'Incomplete OCR results for ' + service);
  const sum = fn => results.reduce((total, r) => total + (fn(r) || 0), 0);
  const pair = (hits, total) => sum(hits) + '/' + sum(total);
  const rate = (edits, total) => (100 * sum(edits) / sum(total)).toFixed(2) + '%';
  const row = [service === 'default' ? 'Default (Rapid)' : 'System', (results.length - failed) + '/' + results.length,
    rate(r => r.edits, r => r.expected), rate(r => r.strict.edits, r => r.strict.expected),
    pair(r => r.order.hits, r => r.order.total), pair(r => r.critical.hits, r => r.critical.total),
    pair(r => r.table?.matchedCells, r => r.table?.totalCells),
    results.filter(r => r.status !== 'PASS').map(r => r.id).join(', ') || '—'];
  const errors = results.filter(r => r.status === 'ERROR').length;
  return {row, errors, blocked: errors > 0 || (service === 'default' && failed > 0)};
}

function main(argv) {
  const opts = options(argv);
  const cases = load(opts.fixtures);
  if (!opts.compare) return run(opts, cases).failed ? 1 : 0;
  const ids = cases.map(c => c.id);
  requireValid(ids.length >= 19 && ids.every(id => /^[a-z0-9-]+$/.test(id)), 'Incomplete public fixture set');
  if (opts.output && fs.existsSync(opts.output)) {
    requireValid(!fs.readdirSync(opts.output).length, 'Choose an empty output directory');
  }
  const lines = ['## Full-page OCR', '', '| Engine | Pages | CER | With spaces | Order | Fields | Cells | Below target |',
    '| --- | --- | --- | --- | --- | --- | --- | --- |'];
  let blocked = false;
  for (const service of ['default', 'system']) {
    const output = opts.output && path.join(opts.output, service);
    const report = run({...opts, service, output}, cases);
    const check = checked(report, ids);
    const {row} = check;
    lines.push('| ' + row.join(' | ') + ' |');
    if (check.blocked) blocked = true;
    if (service === 'system' && report.failed > check.errors) {
      console.log('::warning::System OCR below target on ' + (report.failed - check.errors) +
        ' page(s). Accuracy is reported separately. Runtime errors still block acceptance.');
    }
  }
  lines.push('', 'Every default page must pass. Both engines must return text on every page. ' +
    'System accuracy failures remain visible in the table.');
  for (const line of lines.slice(2)) console.log(ascii(line));
  if (process.env.GITHUB_STEP_SUMMARY) {
    fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, lines.join('\n') + '\n\n');
  }
  return blocked ? 1 : 0;
}

module.exports = {options, validate, score, evaluate, load, checked};
if (require.main === module) {
  try {
    process.exitCode = main(process.argv.slice(2));
  } catch (error) {
    console.error(ascii('OCR benchmark: ' + (error.code ?? error.message)));
    process.exitCode = 2;
  }
}
