import { cleanErrorReport, cleanErrorText, cleanLogText, getErrorLogText } from '#utils/error-reports';

describe('error-reports', () => {
	describe('cleanErrorText', () => {
		test.each([
			[
				'Invalid Form Body\nuser_id[NUMBER_TYPE_COERCE]: Value "typed "text"" is not snowflake.\nname[BASE_TYPE_REQUIRED]: This field is required',
				'Invalid Form Body\nuser_id[NUMBER_TYPE_COERCE]: Value <value> is not snowflake.\nname[BASE_TYPE_REQUIRED]: This field is required'
			],
			['Value "first\nsecond" is not valid', 'Value <value> is not valid'],
			[
				"Failed to request 'https://discord.com/api/webhooks/266624760782258186/token?wait=true' with code 404.",
				"Failed to request '<url>' with code 404."
			],
			['Key (case_id, guild_id)=(1, 266624760782258186) already exists.', 'Key (case_id, guild_id)=(<value>) already exists.'],
			['Unknown member 266624760782258186', 'Unknown member <id>'],
			["Cannot read properties of undefined (reading 'roles')", "Cannot read properties of undefined (reading 'roles')"]
		])('GIVEN %j THEN returns %j', (input, expected) => {
			expect(cleanErrorText(input)).toBe(expected);
		});
	});

	test('GIVEN text for the logs THEN keeps IDs and Discord API routes without their query', () => {
		const text =
			'Value "typed" for 266624760782258186 at https://discord.com/api/v10/guilds/1/members/search?query=typed and https://cdn.example/a.png';
		expect(cleanLogText(text)).toBe('Value <value> for 266624760782258186 at https://discord.com/api/v10/guilds/1/members/search and <url>');
	});

	test('GIVEN an error with a rejected value THEN leaves the value out and keeps the cause', () => {
		const error = Object.assign(new Error('Invalid length', { cause: new Error('Value "typed" is not valid') }), { given: 'typed' });
		const text = getErrorLogText(error);

		expect(text).toContain('Invalid length');
		expect(text).toContain('Caused by: Error: Value <value> is not valid');
		expect(text).not.toContain('typed');
	});

	test('GIVEN a report THEN keeps only the error and its tags', () => {
		const report = cleanErrorReport({
			type: undefined,
			tags: { command: 'ban' },
			server_name: 'host',
			user: { id: '1' },
			request: { url: 'https://api.skyra.pw' },
			extra: { thrown: 'text' },
			breadcrumbs: [{ message: 'text' }],
			exception: { values: [{ type: 'Error', value: 'Unknown member 266624760782258186' }] }
		});

		expect(report).toEqual({
			type: undefined,
			tags: { command: 'ban' },
			exception: { values: [{ type: 'Error', value: 'Unknown member <id>' }] }
		});
	});
});
