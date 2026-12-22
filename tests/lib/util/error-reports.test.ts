import { cleanErrorReport, cleanErrorText } from '#utils/error-reports';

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
