# Troubleshooting and client error procedure

`ibkr-flex` is a local tool. Its configuration, encrypted vault, downloaded
reports and Flex credentials remain on the client machine. This procedure
helps a client distinguish an expected outcome from an actionable failure,
without disclosing a Flex token or financial data.

## First response

1. Stop at the first unexpected error; do not repeatedly change the
   configuration or recreate the vault.
2. Keep the exact command, the displayed error, the time (with timezone) and
   `ibkr-flex-cli --version`.
3. Do not send `ibkr-flex.kdbx`, its passphrase, a Flex token, a complete
   YAML configuration, or a CSV report to support. Redact paths, portfolio
   aliases and report values when they are not needed to understand the issue.
4. Follow the applicable branch below. The configuration import and export
   operations are atomic: a failed import leaves the stored configuration
   unchanged.

## Configuration and vault

| Symptom | Client action |
| --- | --- |
| `YAML schema_version 1 is obsolete` | Update the document to `schema_version: 1.0.1` and make sure every workspace has a `path`. A V1 document that already contains `path` is accepted and normalized in memory. |
| `Unsupported YAML schema_version` | Use a YAML document for the supported version shown in the error. Do not merely rename an unknown format version. |
| `Invalid YAML configuration` | Correct the indicated field and line, then import the file again. Exporting the current configuration first is a safe way to obtain the expected shape. |
| Vault cannot be opened | Check that the intended vault file and passphrase were selected. Do not overwrite or delete it. The preceding encrypted state is retained as `<vault>.bak` after each successful mutation; restore it only after verifying its passphrase, then retain both files until the issue is resolved. |
| No configuration is present | Import the YAML configuration through the interactive menu or `config yaml import`; then complete any missing tokens locally. |

The YAML configuration is not a backup of a token unless it was explicitly
exported with token inclusion. Treat such an export as a secret and do not
attach it to a support request.

## Download outcomes

| Outcome | Meaning and action |
| --- | --- |
| `Statement is not available.` | This is an expected no-data result. The tool does not retry it and advances that query's lower bound. Do not create a placeholder CSV. |
| Temporary Flex response (including throttling) | The tool applies its configured retry. If it still fails, wait before retrying the same run; preserve the response code for support. |
| Invalid credential or Flex Query | Verify the token and numeric Flex Query ID in IBKR Client Portal, then replace the local token or correct the YAML. Never paste the token into a shell command or ticket. |
| Downloaded CSV is rejected | The original rejected file is retained in `sandbox/` for local investigation. Run `validate FILE --type QUERY_TYPE`; keep the file local and compare its header to the relevant schema. |
| A report is absent from inventory | Run `inventory` to identify malformed, multi-month or schema-invalid files. Correct the source report or download it again; do not rename a file merely to force it into inventory. |

## Validation and scan

Validation checks that a report belongs to its declared Flex Query type. A
scan additionally requires every physical column configured in `scan.yaml`.
For either failure, first verify the query type, then inspect only the CSV
header locally. If the report is valid but a mapped field is absent, correct
the local `scan.yaml` mapping and rerun the scan. The scan JSON is a local
derivative: it is not a reason to modify the downloaded IBKR report.

## What to send to support

Send only the minimum diagnostic information:

- CLI version, operating system and installation method;
- redacted command and exact error text;
- operation (`YAML import`, download, validation, inventory or scan), query
  type and approximate time with timezone;
- YAML `schema_version` and whether the relevant workspace has a path;
- for an IBKR response, the numeric response code and whether the retry was
  exhausted.

Never send a vault, vault passphrase, Flex token, API key, complete CSV,
unredacted YAML file or a screenshot that contains any of them. If support
needs to reproduce a schema issue, provide a synthetic header-only CSV and a
redacted `scan.yaml` mapping instead.

## Scope of recovery

This MVP does not provide a server-side recovery service. The KDBX 4.1 vault
is interoperable with KeePassXC as qualified by the project tests, but the
client remains responsible for backing up its local archive and encrypted
vault through its normal workstation backup process. A lost vault passphrase
or token must be replaced locally; it cannot be recovered by the project or
by IBKR through this CLI.
