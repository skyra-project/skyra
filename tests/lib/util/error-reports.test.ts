import { cleanErrorReport, cleanErrorText, cleanLogText, getErrorLogText, getLogText } from '#utils/error-reports';
import { DiscordAPIError } from 'discord.js';

describe('error-reports', () => {
	describe('cleanErrorText', () => {
		test.each([
			[
				'Invalid Form Body\nuser_id[NUMBER_TYPE_COERCE]: Value "typed "text"" is not snowflake.\nname[BASE_TYPE_REQUIRED]: This field is required',
				'Invalid Form Body\nuser_id[NUMBER_TYPE_COERCE]: Value <value> is not snowflake.\nname[BASE_TYPE_REQUIRED]: This field is required'
			],
			['Value "first\nsecond" is not valid', 'Value <value> is not valid'],
			['Value "first "x" more\nsecond" is not valid', 'Value <value> is not valid'],
			['Value "first"\nsecond\n"third" is not valid', 'Value <value> is not valid'],
			['Value "first\n    at home" is not valid', 'Value <value> is not valid'],
			['Value "first\rsecond" is not valid', 'Value <value> is not valid'],
			['Value "first\u2028second" is not valid', 'Value <value> is not valid'],
			['Value "first\u2029second" is not valid', 'Value <value> is not valid'],
			['Value "cut before the end\nsecond', 'Value <value>'],
			['Key (name)=(cut before the end', 'Key (name)=(<value>)'],
			['Key (name)=(first) second "third) already exists.', 'Key (name)<value>'],
			['Key (name)=(first) "second" third) already exists.', 'Key (name)<value> already exists.'],
			['Value "first=(second) third" is not valid', 'Value <value> is not valid'],
			[
				'unique constraint "users"\nDETAIL: Key (name)=(first) already exists.',
				'unique constraint <value>\nDETAIL: Key (name)=(<value>) already exists.'
			],
			[
				'Invalid Form Body\na[X]: Value "first" is wrong\nb[Y]: Value "second" is wrong',
				'Invalid Form Body\na[X]: Value <value> is wrong\nb[Y]: Value <value> is wrong'
			],
			['Key (name)=(first (x) second) already exists.', 'Key (name)=(<value>) already exists.'],
			[
				"Failed to request 'https://discord.com/api/webhooks/266624760782258186/token?wait=true' with code 404.",
				"Failed to request '<url>' with code 404."
			],
			["Failed to request 'https://cdn.example/O'Brien.png?signature=secret'.", "Failed to request '<url>'."],
			['Key (case_id, guild_id)=(1, 266624760782258186) already exists.', 'Key (case_id, guild_id)=(<value>) already exists.'],
			[
				'ConnectorError(ConnectorError { user_facing_error: None, kind: QueryError(PostgresError { code: "22P02", message: "invalid value: \\"typed\\"", severity: "ERROR", detail: None })',
				'ConnectorError(ConnectorError { user_facing_error: None, kind: QueryError(PostgresError { code: "22P02", message: <value>, detail: None })'
			],
			['PostgresError { code: "typed", message: "text" }', 'PostgresError { code: <value> }'],
			['Failing row contains (1, first (x) second, null).', 'Failing row contains (<value>).'],
			['Failing row contains (1, cut before the end', 'Failing row contains (<value>)'],
			[
				'Invalid regular expression: /(?:t+\\W*y+|[z-a]+)/gi: Range out of order in character class',
				'Invalid regular expression: <value>: Range out of order in character class'
			],
			['Invalid regular expression: /cut before the end', 'Invalid regular expression: <value>'],
			['Unknown member 266624760782258186', 'Unknown member <id>'],
			["Cannot read properties of undefined (reading 'roles')", "Cannot read properties of undefined (reading 'roles')"]
		])('GIVEN %j THEN returns %j', (input, expected) => {
			expect(cleanErrorText(input)).toBe(expected);
		});
	});

	test.each(['Key (name)=(first) second', 'Value "first" second', '266624760782258186'])(
		'GIVEN %j over the length limit THEN leaves nothing of it',
		(value) => {
			// The limit is 20,000 characters, so this keeps all but the last 5 of the value:
			const text = cleanErrorText(`${'-'.repeat(20_005 - value.length)}${value}`);
			expect(text).toMatch(/^-+(Key \(name\)<value>|Value <value>)?$/);
		}
	);

	test.each([
		[{ message: 'typed', constructor: { name: 'typed' } }, '[object Object]'],
		[{ error: 'invalid_grant', error_description: 'typed' }, '[object Object] (invalid_grant)'],
		[{ error: 'something typed' }, '[object Object]'],
		[['typed'], '[object Array]'],
		[undefined, 'undefined'],
		['Value "typed"', 'Value <value>']
	])('GIVEN %j instead of an error THEN leaves its contents out', (value, expected) => {
		expect(getLogText(value)).toBe(expected);
	});

	test('GIVEN a report of something other than an error THEN leaves its contents out', () => {
		const report = cleanErrorReport(
			{ type: undefined, exception: { values: [{ type: 'Error', value: 'typed' }] } },
			{ originalException: ['typed'] }
		);
		expect(report?.exception?.values).toEqual([{ type: 'Error', value: '[object Array]' }]);
	});

	test('GIVEN text for the logs THEN keeps IDs and Discord API routes without their query', () => {
		const text =
			'Value "typed" for 266624760782258186 at https://discord.com/api/v10/guilds/1/members/search?query=typed and https://cdn.example/a.png';
		expect(cleanLogText(text)).toBe('Value <value> for 266624760782258186 at https://discord.com/api/v10/guilds/1/members/search and <url>');
	});

	test('GIVEN routes with a token THEN keeps only the ID', () => {
		const text = 'POST https://discord.com/api/v10/webhooks/1/a-b_c?wait=true and /interactions/2/abc/callback';
		expect(cleanLogText(text)).toBe('POST https://discord.com/api/v10/webhooks/1/<token> and /interactions/2/<token>/callback');
	});

	test('GIVEN an error with a rejected value THEN leaves the value out and keeps the cause', () => {
		const error = Object.assign(new Error('Invalid length', { cause: new Error('Value "typed" is not valid') }), { given: 'typed' });
		const text = getErrorLogText(error);

		expect(text).toContain('Invalid length');
		expect(text).toContain('Caused by: Error: Value <value> is not valid');
		expect(text).not.toContain('typed');
	});

	test('GIVEN a cut value THEN keeps the calls of the stack trace', () => {
		const error = new Error('Value "typed\n    at a secret place');
		const text = getErrorLogText(error);

		expect(text).toMatch(/^Error: Value <value>\n {4}at .+:\d+:\d+/);
		expect(text).not.toContain('secret place');
	});

	test('GIVEN a message over the length limit THEN keeps the calls of the stack trace', () => {
		const text = getErrorLogText(new Error(`Value "typed" ${'-'.repeat(20_000)}`));
		expect(text).toMatch(/^Error: Value <value>\n {4}at .+:\d+:\d+/);
	});

	test('GIVEN a changed message over the length limit THEN leaves the first one out', () => {
		const error = new Error(`Value ${'-'.repeat(20_000)} "typed"`);
		error.message = 'Value';
		expect(getErrorLogText(error)).not.toContain('typed');
	});

	test('GIVEN an error of a builder THEN adds the errors in it', () => {
		const error = Object.assign(new Error('Received one or more errors'), { errors: [['typed', new Error('Invalid length')]] });
		const text = getErrorLogText(error);

		expect(text).toContain('Inner error: Error: Invalid length');
		expect(text).not.toContain('typed');
	});

	test('GIVEN a Discord error THEN adds the request without the token', () => {
		const error = new DiscordAPIError(
			{ code: 10015, message: 'Unknown Webhook' },
			10015,
			404,
			'POST',
			'https://discord.com/api/v10/webhooks/1/abc',
			{}
		);
		expect(getErrorLogText(error)).toContain('Request: POST https://discord.com/api/v10/webhooks/1/<token> (404)');
	});

	test.each([
		['code', 'P2002', 'code: P2002'],
		['identifier', 'commands/moderation:roleNotAssignable', 'identifier: commands/moderation:roleNotAssignable'],
		['code', 'something "typed"', null],
		['code', 10015, null]
	])('GIVEN an error with the %s %j THEN only adds a short one', (key, value, expected) => {
		const lines = getErrorLogText(Object.assign(new Error('Failed'), { [key]: value })).split('\n');
		expect(lines.find((line) => line.startsWith(`${key}: `)) ?? null).toBe(expected);
	});

	test('GIVEN errors that contain themselves THEN prints each once', () => {
		const error = new AggregateError([new Error('first'), new Error('second')], 'both');
		error.errors.push(error);
		error.cause = error;

		expect(getErrorLogText(error).match(/^(Inner error: )?(Aggregate)?Error: \w+$/gm)).toEqual([
			'AggregateError: both',
			'Inner error: Error: first',
			'Inner error: Error: second'
		]);
	});

	test('GIVEN a report that cannot be cleaned THEN does not send it', () => {
		expect(cleanErrorReport({ type: undefined, exception: { values: [null!] } })).toBeNull();
	});

	test('GIVEN a report THEN keeps only the error and its tags', () => {
		const report = cleanErrorReport({
			type: undefined,
			tags: { command: 'ban' },
			server_name: 'host',
			transaction: 'GET /guilds/1',
			user: { id: '1' },
			request: { url: 'https://api.skyra.pw' },
			extra: { thrown: 'text' },
			breadcrumbs: [{ message: 'text' }],
			fingerprint: ['266624760782258186'],
			contexts: {
				guild: { id: '266624760782258186' },
				trace: { trace_id: 'a', span_id: 'b', data: { name: 'typed' } },
				runtime: { name: 'node', version: 'v22.0.0' }
			},
			exception: {
				values: [
					{
						type: 'Error',
						value: 'Unknown member 266624760782258186',
						stacktrace: {
							frames: [
								{ filename: 'app:///dist/Skyra.js', lineno: 1 },
								{ filename: 'node:internal/timers', lineno: 1 },
								{ filename: 'home', lineno: 1 },
								{ filename: 'app:///../home', lineno: 1 },
								{ filename: 'app:///home' }
							]
						}
					}
				]
			}
		});

		expect(report).toEqual({
			type: undefined,
			tags: { command: 'ban' },
			contexts: { trace: { trace_id: 'a', span_id: 'b' }, runtime: { name: 'node', version: 'v22.0.0' } },
			exception: {
				values: [
					{
						type: 'Error',
						value: 'Unknown member <id>',
						stacktrace: {
							frames: [
								{ filename: 'app:///dist/Skyra.js', lineno: 1 },
								{ filename: 'node:internal/timers', lineno: 1 }
							]
						}
					}
				]
			}
		});
	});
});
