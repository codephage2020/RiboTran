'use strict';
const assert = require('node:assert/strict');
const {spawnSync} = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {test} = require('node:test');
const {options, score, evaluate, validate, load, checked} = require('./ocr-benchmark.cjs');

const example = {
  image: 'crates/macos/src/ocr/prepare.png',
  lines: ['Left A1', 'Price $12.30', 'Right INV-3141', 'Due 2026-12-31'],
  anchors: ['Left', 'Price', 'Right', 'Due'],
  critical: ['A1', '$12.30', 'INV-3141', '2026-12-31'],
};
const text = example.lines.join('\n');
const limits = {maxCer: 0, minOrder: 1, minCritical: 1};

test('every checked-in image has scorable truth with all anchors and critical fields present', () => {
  const fixtures = load(path.resolve(__dirname, '..', 'tests', 'ocr'));
  const ids = new Set(fixtures.map(f => f.id));
  for (const id of ['long-scroll', 'journal-columns', 'museum-programme', 'invoice-table', 'ferry-log',
    'mail-tilted', 'mail-compressed', 'chinese-report', 'mobile-chat', 'dark-terminal', 'technical-guide',
    'ui-dark-settings', 'ui-dark-services', 'ui-settings', 'ui-services', 'mail-clean',
    'subtitle-sheet', 'workshop-handout', 'bird-notes']) assert(ids.has(id), id);
  for (const {id, fixture} of fixtures) {
    for (const os of ['darwin', 'win32']) assert(fixture.limits?.[os], id + ' ' + os);
    const r = score(fixture, fixture.lines.join('\n'));
    assert.equal(r.cer + r.strict.cer, 0, id);
    assert.equal(r.order.hits, fixture.anchors.length, id);
    assert.equal(r.critical.hits, fixture.critical.length, id);
    if (r.table) assert.deepEqual(r.table.mismatches, [], id);
  }
});

test('engine comparisons cannot skip pages, select a different service or report calibration as acceptance', () => {
  assert.equal(options(['--app', 'a', '--compare', '--diagnostics']).compare, true);
  for (const args of [['--measure'], ['--fixtures', 'other'], ['--service', 'rapid']]) {
    assert.throws(() => options(['--app', 'a', '--compare', ...args]));
  }
  const result = {id: 'example', ...evaluate(example, {text}, limits, false)};
  const report = {platform: process.platform, service: 'default', failed: 0, measured: 0, results: [result]};
  const ids = ['example'];
  assert.equal(checked(report, ids).row[1], '1/1');
  assert.throws(() => checked(report, ['example', 'missing']));
  for (const diff of [{service: 'other'}, {platform: 'other'}, {measured: 1}, {failed: 1},
    {results: [{...result, status: 'MEASURE'}]}, {results: [{...result, limits: undefined}]}]) {
    assert.throws(() => checked({...report, ...diff}, ids));
  }
  const empty = {id: 'example', ...evaluate(example, {text: ''}, limits, false)};
  assert.equal(checked({...report, service: 'system', failed: 1, results: [empty]}, ids).errors, 1);
});

test('comparison keeps native accuracy failures visible and blocks every engine error', () => {
  const check = (service, response) => {
    const result = {id: 'example', ...evaluate(example, response, limits, false)};
    const report = {platform: process.platform, service, measured: 0,
      failed: Number(result.status !== 'PASS'), results: [result]};
    return checked(report, ['example']);
  };
  const wrong = {text: text.replace('$12.30', '$12.80')};
  assert.equal(check('default', wrong).blocked, true);
  const native = check('system', wrong);
  assert.equal(native.blocked, false);
  assert.equal(native.row[1], '0/1');
  assert.equal(native.row.at(-1), 'example');
  for (const service of ['system', 'default']) {
    assert.equal(check(service, {text}).blocked, false);
    for (const err of [{text: '  \n'}, {error: 'ETIMEDOUT'}, {error: 'exit=1'}, {error: 'invalid OCR response'}]) {
      assert.equal(check(service, err).blocked, true);
    }
  }
});

test('accounting negatives and trailing signs are not positive amounts', () => {
  for (const amount of ['$12.30', '¥1,256.90', '12.30', 'USD 128.50']) {
    const f = {...example, lines: ['Total ' + amount], anchors: ['Total'], critical: [amount]};
    for (const changed of [amount + '-', amount + ' −', amount + ' －', '(' + amount + ')',
      '（ ' + amount + ' ）', '- ' + amount, '−' + amount]) {
      assert.equal(score(f, 'Total ' + changed).critical.hits, 0, changed);
    }
    for (const valid of [amount + '.', amount + ' (paid)', amount + ' — paid']) {
      assert.equal(score(f, 'Total ' + valid).critical.hits, 1, valid);
    }
  }
  const signed = {...example, lines: ['Refund ($42.00)', 'Credit 59.99-'],
    anchors: ['Refund', 'Credit'], critical: ['($42.00)', '59.99-']};
  assert.equal(score(signed, 'Refund ( $ 42 . 00 )\nCredit 59.99 -').critical.hits, 2);
  assert.equal(score(signed, 'Refund $42.00\nCredit 59.99').critical.hits, 0);
});

test('explicit table boundaries survive whitespace normalization and enforce structure independently', () => {
  const rows = ['物品\t数量\t单价\t金额', 'Desk lamp\t12\t12.75\t$153.00', 'Cable\t\t42.00\t$42.00'];
  const f = {...example, lines: ['Order summary', ...rows, 'Approved'], anchors: ['Order', 'Desk', 'Cable'],
    critical: ['12.75', '$153.00', 'Desk lamp 12 12.75 $153.00']};
  const good = f.lines.join('\n');
  const spaced = good.replace('物品', '物 品').replace('Desk lamp', 'D e s k  lamp')
    .replace('12\t12.75', '１ ２\t １ ２ ． ７ ５ ').replaceAll('\n', '\r\n');
  const r = evaluate(f, {text: spaced}, limits);
  assert.equal(r.status, 'PASS');
  assert.equal(r.table.hits, 3);
  assert.equal(r.table.matchedCells, 12);
  assert.ok(r.strict.edits > 0);
  const shifted = good.replace('12\t12.75', '1\t212.75');
  const loose = {maxCer: 1, minOrder: 0, minCritical: 0};
  for (const bad of [shifted, good.replaceAll('\t', ' '), good.replace('\t12.75', '\n12.75'),
    good.replace('\t\t', '\t'), good.replace('Cable\t\t', 'Cable\t\t\t'), good.replace('\t12\t', '\t12\t\t'),
    good.replace('\nCable', '\n\nCable'), good.replace('\nCable', '\nDetail\nCable'),
    good.replace(rows[1], rows[1] + '\n' + rows[1]), good.replace(rows[2], ''),
    good.replace(rows.slice(1).join('\n'), rows.slice(1).reverse().join('\n'))]) {
    const result = evaluate(f, {text: bad}, loose);
    assert.equal(result.status, 'FAIL', bad);
    assert.deepEqual(result.missed, ['table']);
    assert.ok(result.table.mismatches.length > 0);
    const measured = evaluate(f, {text: bad}, loose, true);
    assert.equal(measured.status, 'MEASURE');
    assert.deepEqual(measured.table, result.table);
    assert.deepEqual(measured.missed, ['table']);
  }
  const fail = score(f, shifted);
  assert.equal(fail.cer, 0);
  assert.deepEqual(fail.table.mismatches, [{row: 2, expected: 4, actual: 4, columns: [2, 3], split: false}]);
  assert.ok(fail.critical.missing.includes(f.critical[2]));
  assert.equal(evaluate(f, {text: shifted}).status, 'FAIL');
  assert.equal(evaluate(f, {text: ''}, loose, true).status, 'ERROR');
});

test('invoice checks all columns including the header and detects shifted numeric boundaries', () => {
  const {fixture} = load(path.resolve(__dirname, '..', 'tests', 'ocr')).find(x => x.id === 'invoice-table');
  const input = fixture.lines.join('\n');
  const reference = score(fixture, input);
  assert.equal(reference.table.total, 15);
  assert.equal(reference.table.totalCells, 75);
  for (const altered of [input.replace('12\t12.75', '1\t212.75'), input.replace('Unit price\tAmount', 'Unit\tprice Amount'),
    input.replace('12\t12.75\t153.00', '12\n12.75\n153.00')]) {
    const r = evaluate(fixture, {text: altered}, fixture.limits.darwin);
    assert.equal(r.cer, 0);
    assert.equal(r.status, 'FAIL');
    assert.ok(r.missed.includes('table'));
  }
  for (const altered of ['($4524.45)', '$4524.45-']) {
    const r = score(fixture, input.replace('$4524.45', altered));
    assert.deepEqual(r.critical.missing, ['$4524.45']);
  }
});

test('CER counts Unicode code points, normalizes compatibility forms and retains case and punctuation', () => {
  const f = {...example, lines: ['第 １ 页', 'Price $12.30', '😀'], anchors: ['第1页', 'Price'], critical: ['$12.30']};
  const actual = '第1页\nPrice $12.30\n😀';
  const exact = score(f, actual);
  assert.equal(exact.expected, [...'第1页Price$12.30😀'].length);
  assert.equal(exact.cer, 0);
  assert.equal(exact.strict.edits, 2);
  assert.equal(score(f, actual.replace('😀', '')).edits, 1);
  assert.equal(score(f, actual.replace('Price $', 'price €')).edits, 2);
  assert.equal(score(f, actual.repeat(3)).cer, 2);
});

test('Windows-like word spacing and fullwidth forms preserve content, while changed symbols still fail', () => {
  const f = {...example, lines: ['接驳车 B12', '时间 08:46', '金额 ¥1,256.90'],
    anchors: ['接驳车', '时间', '金额'], critical: ['B12', '08:46', '¥1,256.90']};
  const spaced = '接 驳 车 B １ ２\n时 间 08 ： 46\n金 额 ￥ 1 ， 256 ． 90';
  const correct = score(f, spaced);
  assert.equal(correct.cer, 0);
  assert.ok(correct.strict.cer > 0);
  assert.equal(correct.critical.hits, 3);
  assert.equal(correct.order.hits, 3);
  for (const wrong of ['08 · 46', 'O8 : 46', '08 : 46 : 05']) {
    assert.deepEqual(score(f, spaced.replace('08 ： 46', wrong)).critical.missing, ['08:46']);
  }
  assert.deepEqual(score(f, spaced.replace('￥', '- ￥')).critical.missing, ['¥1,256.90']);
});

test('reading order penalizes dropped lines, interleaved columns, swapped columns and reversal', () => {
  const read = (...indices) => score(example, indices.map(i => example.lines[i]).join('\n'));
  const dropped = read(0, 1, 3);
  assert.equal(dropped.order.hits, 3);
  assert.equal(dropped.order.outOfOrder, 0);
  assert.equal(dropped.order.total, 4);
  assert.deepEqual(dropped.order.missing, ['Right']);
  assert.deepEqual(dropped.critical.missing, ['INV-3141']);
  assert.equal(read(0, 2, 1, 3).order.hits, 3);
  assert.equal(read(0, 2, 1, 3).order.outOfOrder, 1);
  assert.equal(read(2, 3, 0, 1).order.hits, 2);
  assert.equal(read(3, 2, 1, 0).order.hits, 1);
  assert.equal(read(3, 0, 1, 2).order.hits, 3); // A greedy first position loses two hits.
  const duplicate = read(0, 0, 2, 3);
  assert.equal(duplicate.order.hits, 3);
  assert.deepEqual(duplicate.order.repeated, ['Left']);
  assert.equal(read(2, 0, 1, 2, 3).order.hits, 4);
});

test('critical fields reject wrong currency, changed digits, suffixes and embedded tokens', () => {
  for (const [expected, wrong] of [
    ['$12.30', ['12.30', '€12.30', 'US$12.30', '-$12.30', '$12.3', '$12.300', '$12.30%', '$12.39']],
    ['INV-3141', ['INV-3411', 'XINV-3141', 'INV-31410', 'INV-3141-7', 'INV-314I']],
    ['2026-12-31', ['2026-12-30', '2026-12-310', '12026-12-31']],
  ]) {
    for (const value of wrong) {
      assert.deepEqual(score(example, text.replace(expected, value)).critical.missing, [expected], value);
    }
  }
  const repeated = {...example, lines: ['Left A1', 'Right A1'], anchors: ['Left', 'Right'], critical: ['A1', 'A1']};
  assert.equal(score(repeated, 'Left A1 Right').critical.hits, 1);
  assert.equal(score(repeated, 'Left A1 Right A1').critical.hits, 2);
  const plain = {...example, lines: ['Amount 12.30'], anchors: ['Amount'], critical: ['12.30']};
  for (const wrong of ['112.30', '3,012.30', '$12.30', '12.30.5']) {
    assert.equal(score(plain, 'Amount ' + wrong).critical.hits, 0);
  }
  const names = {...example, lines: ['Send team@example.org log.pdf'], anchors: ['Send'],
    critical: ['team@example.org', 'log.pdf']};
  assert.equal(score(names, 'Send team@example.org.net log.pdf.exe').critical.hits, 0);
  assert.equal(score(names, 'Send team@example.org, log.pdf.').critical.hits, 2);
});

test('critical values stay with their labels and in reference order even between the same anchors', () => {
  const fixtures = load(path.resolve(__dirname, '..', 'tests', 'ocr'));
  for (const [id, first, second] of [
    ['mail-clean', '$12,480.50', '$356.75'], ['mail-clean', '13:45', '15:10'],
    ['journal-columns', '71%', '89%'], ['journal-columns', '07:12', '07:15'],
    ['chinese-report', '21:30', '21:00'],
  ]) {
    const {fixture} = fixtures.find(item => item.id === id);
    const swapped = fixture.lines.join('\n').replace(first, '\0').replace(second, first).replace('\0', second);
    const r = evaluate(fixture, {text: swapped}, fixture.limits.win32);
    assert.equal(r.status, 'FAIL', id);
    assert.deepEqual(r.missed, ['critical']);
    assert.deepEqual(r.critical.missing, [first, second]);
  }
  const f = {...example, lines: ['Total $12.30', 'Refund pending'], anchors: ['Total', 'Refund'], critical: ['$12.30']};
  assert.equal(score(f, 'Total\nRefund $12.30 pending').critical.hits, 0);
  const reversedList = {...example, critical: [...example.critical].reverse()};
  assert.equal(score(reversedList, text).critical.hits, 4);
});

test('spaces cannot hide extra digits in an amount, code, date or time', () => {
  const fixtures = load(path.resolve(__dirname, '..', 'tests', 'ocr'));
  for (const [id, field, changed] of [
    ['invoice-table', '$4524.45', '$4524.45 0'], ['invoice-table', 'INV-48372', 'INV-48372 8'],
    ['invoice-table', '2026-11-30', '2026-11-30 0'], ['journal-columns', '07:12', '07:12 3'],
    ['journal-columns', '07:12', '8 07:12'], ['ferry-log', '1000', '1000 0'],
    ['mail-clean', 'TR-85621', 'TR-85621 - 2'],
  ]) {
    const {fixture} = fixtures.find(item => item.id === id);
    const wrong = {text: fixture.lines.join('\n').replace(field, changed)};
    const result = evaluate(fixture, wrong, fixture.limits.darwin);
    assert.equal(result.status, 'FAIL', changed);
    assert.ok(result.missed.includes('critical'), changed);
    const measured = evaluate(fixture, wrong, fixture.limits.darwin, true);
    assert.equal(measured.status, 'MEASURE');
    assert.deepEqual(measured.critical, result.critical);
  }
  const f = {...example, lines: ['Time 07:12', '8 seats'], anchors: ['Time'], critical: ['07:12', '8']};
  assert.equal(score(f, 'Time 0 7 : １ ２\n8 seats').critical.hits, 2);
});

test('invalid truth, ambiguous anchors, missing options and malformed limits are rejected', () => {
  assert.equal(options(['--app', 'a']).service, 'default');
  for (const service of ['system', 'rapid', 'default']) {
    assert.equal(options(['--app', 'a', '--service', service]).service, service);
  }
  for (const service of ['baidu', 'cloud', 'DEFAULT', '']) {
    assert.throws(() => options(['--app', 'a', '--service', service]));
  }
  assert.equal(options(['--app', 'a', '--diagnostics']).diagnostics, true);
  assert.throws(() => options(['--app', 'a', '--fixtures', 'private', '--diagnostics']));
  for (const args of [[], ['--app'], ['--app', '--measure'], ['--app', 'a', '--output'],
    ['--app', 'a', '--fixtures', ''], ['--app', 'a', '--app', 'b'], ['--app', 'a', '--unknown']]) {
    assert.throws(() => options(args));
  }
  validate({...example, limits: {darwin: limits, win32: limits}});
  for (const bad of [{image: '../bad.png'}, {lines: []}, {lines: [' ']}, {anchors: []}, {critical: []},
    {anchors: ['Left', 'Left']}, {anchors: ['Right', 'Left']}, {anchors: ['Left', 'Missing']},
    {lines: [...example.lines, 'Left']}, {critical: ['A1', 'A1']}, {critical: ['3141']},
    {limits: {}}, {limits: {windows: limits}}, {limits: {darwin: {...limits, minOrder: 2}}},
    {limits: {win32: {maxCer: 0.1}}}, {limit: limits}]) {
    assert.throws(() => validate({...example, ...bad}), JSON.stringify(bad));
  }
});

test('measurement skips thresholds only, and empty or failed responses always fail', () => {
  const wrong = {text: text.replace('A1', 'A2')};
  assert.equal(evaluate(example, {text}, limits).status, 'PASS');
  assert.equal(evaluate(example, wrong, limits).status, 'FAIL');
  assert.equal(evaluate(example, wrong, limits, true).status, 'MEASURE');
  assert.equal(evaluate(example, wrong, undefined, true).status, 'MEASURE');
  assert.equal(evaluate(example, {text}).status, 'FAIL');
  assert.deepEqual(evaluate(example, {text}).missed, ['limits']);
  const threshold = {maxCer: score(example, wrong.text).cer, minOrder: 1, minCritical: 0.75};
  assert.equal(evaluate(example, wrong, threshold).status, 'PASS');
  assert.deepEqual(evaluate(example, wrong, {...threshold, minCritical: 0.76}).missed, ['critical']);
  assert.deepEqual(evaluate(example, wrong, {...threshold, maxCer: 0}).missed, ['CER']);
  const reversed = {text: [...example.lines].reverse().join('\n')};
  assert.deepEqual(evaluate(example, reversed, {...limits, maxCer: 1}).missed, ['order', 'critical']);
  assert.deepEqual(evaluate(example, reversed, {...limits, maxCer: 1, minCritical: 0}).missed, ['order']);
  for (const response of [{text: ''}, {text: ' \n'}, {text, error: 'exit=1'}]) {
    const r = evaluate(example, response, limits, true);
    assert.equal(r.status, 'ERROR');
    assert.equal(r.cer, 1);
    assert.equal(r.order.hits + r.critical.hits, 0);
  }
});

test('the CLI fails closed on an unusable executable and preserves the diagnostic files', t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'ocr-test-'));
  t.after(() => fs.rmSync(dir, {recursive: true, force: true}));
  assert.throws(() => load(dir), /No OCR fixtures/);
  fs.writeFileSync(path.join(dir, 'sample.json'), JSON.stringify(example));
  const out = path.join(dir, 'output');
  // Node rejects the app's --json option on every platform. No native OCR or GUI is needed.
  const result = spawnSync(process.execPath, [require.resolve('./ocr-benchmark.cjs'),
    '--app', process.execPath, '--measure', '--fixtures', dir, '--output', out], {cwd: dir, encoding: 'utf8'});
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /ERROR sample/);
  assert.doesNotMatch(result.stdout, /[^\x00-\x7f]/);
  assert.equal(fs.readFileSync(path.join(out, 'sample.expected.txt'), 'utf8'), text);
  assert.equal(fs.readFileSync(path.join(out, 'sample.actual.txt'), 'utf8'), '');
  assert.equal(JSON.parse(fs.readFileSync(path.join(out, 'summary.json'))).failed, 1);
});
