# Publishing a Driver Hub-compatible driver

A release lets Driver Hub discover one driver's updates and lets an operator install the same image at a disconnected site. Publishing is optional. The usual [driver contribution requirements](../CONTRIBUTING.md#driver-expectations) still apply. A release is not Nevion certification. It requires no change to the VideoIPath External Driver API. What Driver Hub requires of the driver itself, such as its image, inputs, runtime behaviour and health endpoint, is in [Driver Hub compatibility](#driver-hub-compatibility), which ends with a checklist.

## What to publish

Choose a repository-unique `driverId`, such as `exampleco-meter`. Keep it across directory moves and display-name changes; it identifies the software, not a device's `node_id`. Version each driver independently using [Semantic Versioning](https://semver.org/). Tag the reviewed source commit `drivers/<driverId>/v<version>`, for example `drivers/exampleco-meter/v1.4.0`. Mark a prerelease such as `1.5.0-rc.1` as a GitHub prerelease.

Contributed drivers use `Drivers/<Vendor>/<Driver>`. The schema also accepts `examples/rust_example` so the [Rust teaching example](../examples/rust_example/README.md) can exercise the same packaging and offline import contract under the stable ID `rust-example`. A locally packaged example is a customer build, not an upstream release.

Attach these four files to the **same GitHub Release**:

| Asset | Contents |
| --- | --- |
| `driver-release.json` | Version, source, platforms, and identities of the other three files. See the [release record schema](schemas/driver-release-v1.schema.json). |
| `driver-config.json` | Byte-for-byte copy of the input declaration in the tagged driver directory. See the [input declaration schema](schemas/driver-config-v1.schema.json). Actual site settings never go here. |
| `<name>.oci.tar.gz` | A gzip-compressed OCI image layout: `oci-layout`, `index.json`, and all referenced blobs. `index.json` points to one released manifest or multi-platform index. No external layers, builds or registry access may be needed at installation. |
| `deployment.tar.gz` | At its root: `README.md`, `compose.yaml`, and `RELEASE-NOTES.md`. Include referenced runtime files and redistribution notices at their documented relative paths. Package only reviewed regular files and directories; exclude site data, credentials and links outside the package. |

Example `driver-release.json` (illustrative hashes):

```json
{
  "schemaVersion": 1,
  "driverId": "exampleco-meter",
  "displayName": "ExampleCo Meter",
  "implementationLanguage": "go",
  "version": "1.4.0",
  "source": {
    "commit": "0123456789abcdef0123456789abcdef01234567",
    "directory": "Drivers/ExampleCo/Meter"
  },
  "configuration": {
    "file": "driver-config.json",
    "sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
  },
  "image": {
    "digest": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "platforms": ["linux/amd64"],
    "archive": "exampleco-meter-1.4.0.oci.tar.gz",
    "archiveSha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
  },
  "deploymentBundle": {
    "file": "deployment.tar.gz",
    "sha256": "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"
  }
}
```

File checksums are SHA-256 of the **downloaded bytes**, including compression. `image.digest` is the descriptor digest of the released manifest or index inside the layout, not the hash of the tarball, wrapper `index.json`, Docker image ID, or local tag. `platforms` lists runnable OCI `os/architecture[/variant]` combinations. Both JSON files use UTF-8. Validate the release record against release schema v1 and the input declaration against its declared config schema (v1 or v2). Bundle the schemas with the consumer for offline validation.

### Primary implementation language (optional)

`implementationLanguage` describes the driver itself for this release. A Go driver packaged with Python scripts declares `go`. For a mixed-language driver, choose the primary language or omit the field if there is no clear choice. **Absent means not declared.** Consumers can read this field directly from `driver-release.json`.

Use a lowercase identifier starting with an ASCII letter, followed by lowercase letters or digits, with optional hyphens between groups (for example `rust`, `go`, `python`, or `objective-c`). There is no list of approved languages.

If you write the release record directly, set the field there. If your packager generates the record, commit an optional `driver-release-metadata.json` beside the driver's `driver-config.json`:

```json
{"implementationLanguage": "go"}
```

When assembling the record, copy the field from that file at the **release commit**. A missing file or `{}` contributes no field. Python packagers can use `driverhub_contract.read_release_metadata(repo, commit, directory)` from `tools/`, as the [Rust example packager](../examples/rust_example/scripts/package-driverhub.py) does. This source file is not a fifth release asset.

## Declare what the image reads

Keep `driver-config.json` next to the driver's `README.md`. Stable input names let an operator reuse settings across versions; the binding tells Driver Hub where this particular image reads each value. Declare all configurable driver inputs needed for the documented deployment, including the VideoIPath connection and stable device identity where supplied to the image. Packaging controls such as `DRIVER_IMAGE`, host paths, and the Compose project name are deployment settings, not inputs to the driver.

```json
{
  "schemaVersion": 1,
  "inputs": [
    {"name": "videoipathUrl", "type": "string", "required": true, "minLength": 1, "env": "VIDEOIPATH_URL"},
    {"name": "nodeId", "type": "string", "required": true, "env": "VIDEOIPATH_NODE_ID"},
    {"name": "videoipathToken", "type": "string", "required": true, "secret": true, "file": "/run/secrets/videoipath-token"},
    {"name": "deviceHost", "type": "string", "required": true, "minLength": 1, "env": "DEVICE_HOST"},
    {"name": "devicePort", "type": "integer", "required": false, "default": 443, "minimum": 1, "maximum": 65535, "env": "DEVICE_PORT"}
  ]
}
```

- Use a unique `name` and exactly one unique binding per input: `env` is the container environment variable; `file` is the absolute **container** path where the image reads the value. The packaged Compose service must forward or mount the corresponding value. A file binding is not a customer host path.
- Values are JSON strings, integers or booleans; `null` is not an input value. Check string lengths in Unicode code points and integer bounds inclusively. Reject inverted bounds and defaults outside them. Apply a default only if the input is absent; reject an absent required input without a default. Leave an absent optional input unbound unless it has a default. Deliver strings literally as UTF-8, integers as decimal text and booleans as `true` or `false`; do not append a newline to file values.
- `secret: true` means the operator supplies a site-local credential reference. Resolve it only at deployment and bind its value as declared; prefer a read-only file when the image supports it. Never publish a secret or secret default, or report its value in validation messages.
- Driver Hub's exact rules, including the inputs it supplies itself and how secret values reach the container, are in [Declaration](#declaration-driver-configjson).
- On install, upgrade, migration **and rollback**, validate the intended settings against the **target version's** declaration. Report missing, unrecognized, wrongly typed or out-of-range settings by name and check required credential references are available before stopping the running instance. A newly required credential or a saved port of `70000` in the example must block cutover even offline. Passing this check does not establish device connectivity or VideoIPath approval.

## Make the release runnable offline

Use one released driver image per deployment. The packaged Compose service uses `image: "${DRIVER_IMAGE:?Set DRIVER_IMAGE}"` and no `build:`. Use `pull_policy: never` or the equivalent launch option. The process must start without downloading code, dependencies, or other images. Device, VideoIPath and other documented site-local connections are expected. The [Rust Compose example](../examples/rust_example/compose.yaml) illustrates local image selection; it is not a commissioned release.

The bundled README must tell an operator how to supply settings and credential files, prepare local paths and permissions, preserve the device's `node_id` and persistent state, and check both registration and device operation. Document tested device/firmware/VideoIPath combinations separately from expected compatibility. Put upgrade steps, required backups and downgrade limits in `RELEASE-NOTES.md` and the GitHub Release body. Verify redistribution rights for the **whole image**, including vendor SDKs; provide notices and corresponding source where required. Drivers with non-redistributable dependencies can still use the source contribution path.

## Publish a version

1. The contributor submits the driver, declaration, Compose configuration and documentation for review. A repository maintainer checks the driver ID and authorizes a publisher with tag/release access. Protect release tags and use immutable GitHub releases where available. Never move a published tag or replace its assets; any change to released bytes requires a new version.
2. Build from the exact reviewed commit. Test the **candidate image** using the packaged configuration on the declared platforms. Describe what was tested and distinguish simulated or untested combinations from verified ones. Neither a validation record nor live commissioning is required to publish a Driver Hub package. Export those same manifests and layers; do not rebuild between testing and publication.
3. Stage the release files. For example, in a POSIX shell at the repository root, with the reviewed tag available locally, export its tracked files into an empty staging directory. This example driver needs only three deployment files; add any other runtime files and notices explicitly.

   ```sh
   set -eu
   tag=drivers/exampleco-meter/v1.4.0
   dir=Drivers/ExampleCo/Meter
   commit=$(git rev-parse "$tag^{commit}")
   out=$(mktemp -d)
   git show "$commit:$dir/driver-config.json" > "$out/driver-config.json"
   git show "$commit:$dir/RELEASE-NOTES.md" > "$out/notes.md"
   printf '\n[Driver README at this revision](https://github.com/VideoIPath/VideoIPath_External_Drivers/blob/%s/%s/README.md)\n' \
     "$commit" "$dir" >> "$out/notes.md"
   git archive --format=tar.gz --output="$out/deployment.tar.gz" "$commit:$dir" \
     README.md compose.yaml RELEASE-NOTES.md
   ```

   For a tested OCI manifest/index already in a registry, export it by digest, for example with Skopeo (`TESTED_IMAGE` is `registry/repository@sha256:…`):

   ```sh
   skopeo copy --all --preserve-digests "docker://$TESTED_IMAGE" \
     "oci-archive:$out/image.tar"
   gzip -n "$out/image.tar"
   mv "$out/image.tar.gz" "$out/exampleco-meter-1.4.0.oci.tar.gz"
   (cd "$out" && sha256sum driver-config.json deployment.tar.gz *.oci.tar.gz)
   ```

   A local OCI layout from the tested build is equally valid. Fill the release record from the commit, exported descriptors and final file hashes. A registry is never required at the deployment site.
4. Validate both schemas, then verify their cross-file claims: tag ID and version, peeled commit, source directory and exact declaration bytes, all three file hashes, root image digest, and digest and size of every referenced blob. The runnable platforms in the archive must equal the declaration. Reject incomplete archives even if the outer checksum matches. Check the bundled Compose bindings against what the image actually reads. Exercise the offline install below with an empty image cache, including rejection of an altered asset and invalid settings before cutover.
5. Push the reviewed tag and upload all four verified files to a **draft** GitHub Release. For example, after the tag is on GitHub:

   ```sh
   gh release create "$tag" --verify-tag --draft --title "ExampleCo Meter 1.4.0" \
     --notes-file "$out/notes.md" "$out/driver-release.json" "$out/driver-config.json" \
     "$out/exampleco-meter-1.4.0.oci.tar.gz" "$out/deployment.tar.gz"
   ```

   Add `--prerelease` for a prerelease. Publish the complete draft once its assets have been verified.

## Discovery, import and recovery

Enumerate all pages of published GitHub Releases from the trusted repository. Match the tag convention, verify its record, and compare SemVer **only within the same `driverId`**. Ignore drafts, unrelated tags, repository-wide “Latest” and source-only directories. Exclude GitHub prereleases and SemVer prereleases from stable suggestions; equal SemVer precedence (including versions differing only in build metadata) is not an upgrade.

Download the four assets together on a trusted workstation. Verify the release against the authorized upstream publisher before transfer, or use the site's trusted signing/verification process. File hashes alone do not authenticate a publisher. At import, recheck the schemas, file hashes, declaration and OCI contents offline before cataloging the package as installable. Reject unknown schemas, missing or conflicting content, unsafe archive paths or links, and attempts to overwrite a known `(driverId, version)` with different bytes. An identical re-import is a no-op. Retain the original assets; select a matching runnable platform before deployment.

For a manual installation on a matching Linux host, the following shows the last step **after verification**. With Skopeo and Docker Compose v2 installed locally, run from the transferred release directory; the deployment directory must be new. Supply the site settings and credential mounts as described in the bundled README before starting Compose.

```sh
set -eu
gzip -dc exampleco-meter-1.4.0.oci.tar.gz > image.tar
export DRIVER_IMAGE=local/exampleco-meter:1.4.0
skopeo copy oci-archive:image.tar "docker-daemon:$DRIVER_IMAGE"
mkdir deployment
tar -xzf deployment.tar.gz -C deployment
# Supply site settings, then start under this device's persistent project name.
docker compose -p meter01 -f deployment/compose.yaml up -d --no-build --pull never
```

Driver Hub does not use the deployment bundle or Compose. It verifies the release, distributes the image to its Nomad clients itself and runs it as a Nomad job; see [Driver Hub compatibility](#driver-hub-compatibility). For a manual installation, bind `DRIVER_IMAGE` to the **verified local image**, not a mutable registry tag. On host replacement, import the retained release, restore site configuration, credential references and state, and transfer ownership of the same `node_id` before starting the replacement. For rollback, select a previously retained release, check that version's inputs and follow its state-restore instructions. Keeping an image does not undo a data migration.

Keep customer-built images in a separate local catalog namespace with their actual image digest, source revision and matching configuration declaration. A build from a release tag is still a customer build and must never replace or impersonate an upstream release. Scheduling, credential storage, site approval and host operations belong to the deployment environment.

## Driver Hub compatibility

Driver Hub is a separate application that lists this repository's driver releases and deploys one instance of a driver per device as a HashiCorp Nomad job. VideoIPath itself does not deploy external drivers. Supporting Driver Hub is **optional**: a driver that does not meet these requirements can still be contributed and released. This section describes what Driver Hub checks and expects, and ends with a [checklist](#driver-hub-checklist).

To see whether Driver Hub could build and deploy a driver directory, run this from the repository root (Python 3.11+ with `jsonschema`):

```sh
python3 tools/validate-driver.py directory Drivers/<Vendor>/<Driver>
```

The [Drivers workflow](../.github/workflows/drivers.yml) runs the same check on every pull request and reports the result as annotations and a job summary. It never fails the pull request. See [tools/README.md](../tools/README.md) for the other checks, including a check of a release's assets.

### Listing and versions

- Driver Hub lists the repository's GitHub Releases. A release counts only if it is published (not a draft), its tag matches `drivers/<driverId>/v<version>`, and it has an uploaded asset named exactly `driver-release.json`.
- `driverId` is lowercase letters and digits in hyphen-separated groups, such as `exampleco-meter`. `version` is [Semantic Versioning 2.0.0](https://semver.org/) without a leading `v` and without leading zeros.
- A release is a prerelease if it is marked as one on GitHub, or if its version (ignoring `+build` metadata) contains `-`. Driver Hub hides prereleases unless the operator asks for them.
- Versions starting `0.0.0-local.` are reserved for Driver Hub's own builds and are refused.

### Release record and assets

`driver-release.json` is described in [What to publish](#what-to-publish). Driver Hub requires:

- `schemaVersion` 1, and `driverId` and `version` equal to the tag's.
- A non-empty `displayName`.
- `source.commit` as 40 lowercase hex characters, and a non-empty `source.directory`.
- `origin` absent or `"maintainer"`.
- `configuration.file` set to `driver-config.json`, and `configuration.sha256` set to the SHA-256 of that asset's bytes.
- `image.digest` as `sha256:<64 hex>`, the digest of the root manifest or index descriptor. `image.archive` names an uploaded asset matching `[A-Za-z0-9_.-]+.tar.gz` (this repository uses `.oci.tar.gz`). `image.archiveSha256` is the SHA-256 of the archive's bytes. `image.platforms` is a non-empty list such as `["linux/amd64"]`.
- The assets named by `configuration.file` and `image.archive` uploaded on the same release.

Driver Hub ignores `deploymentBundle`; it is this repository's convention for manual Compose installations.

### Image

- The archive is a gzipped OCI image layout: `oci-layout` with `imageLayoutVersion` 1.0.0, `index.json`, and `blobs/sha256/…`. It is at most 2 GiB to download, 8 GiB expanded and 32,768 entries.
- The root is `image.digest`. It is either one image manifest, or an index with exactly one manifest per platform, each with a platform descriptor. Build without attestations (`docker buildx build --provenance=false --sbom=false`), so the index holds only runnable images.
- Every reachable blob must be present with the right size and SHA-256. Every image config must state `os` and `architecture` (and `variant`, if any). Every platform listed in the record must be in the image.
- Driver Hub runs `linux/amd64` and `linux/arm64`, and places a driver only on architectures its image contains. A multi-platform image runs on a mixed cluster.

### Declaration (`driver-config.json`)

The top level has `schemaVersion` 1 (or [2](#declaration-schemaversion-2), below), `inputs` (an array), and optionally `controlHealth`, [`deviceHealth`](#device-connection-devicehealth), `nodeIdInput` and `videoIPathInputs`. Each input:

| Field | Rule |
| --- | --- |
| `name` | Required. Matches `^[A-Za-z][A-Za-z0-9_.-]*$` and is unique. |
| `type` | Required. `string`, `integer` or `boolean`. |
| `required` | Required. A boolean. |
| `env` or `file` | Exactly one. `env` is an environment variable name matching `^[A-Za-z_][A-Za-z0-9_]*$` that does not start with `NOMAD_`. `file` is an absolute container path made of `[A-Za-z0-9_.-]` segments, with no `.` or `..` segment; it is mounted read-only. No two inputs share a binding. |
| `secret` | Optional boolean. Strings only, and never with a `default`. |
| `default` | Optional. Must itself be valid for the input: right type, within the bounds. |
| `minimum`, `maximum` | Optional. Integers only, `minimum` ≤ `maximum`. |
| `minLength`, `maxLength` | Optional. Strings only, integers ≥ 0, `minLength` ≤ `maxLength`. Driver Hub enforces them on non-secret values and reports a value that is too long as `too_long`. On secrets they are accepted but not applied. |
| `description` | Optional. A non-empty string of at most 1,000 characters, shown to operators as the input's hint. |

In version 1, any other input property, such as `label` or `enum`, is refused. [`schemaVersion` 2](#declaration-schemaversion-2) adds `url` and `enum`.

**Inputs Driver Hub supplies.** Operators cannot override these:

- `VIDEOIPATH_NODE_ID` is always set to the device's stable, lowercase, non-nil UUID, whether or not the driver declares it.
- `VIDEOIPATH_URL` and `VIDEOIPATH_TOKEN` are filled from the site when the device takes its VideoIPath target from the site, which is the default. The URL is the site's VideoIPath endpoint, normally the complete `wss://<host>/x-driver/v1`; the token is reserved for the device from a pool. With a version 1 declaration Driver Hub cannot tell which URLs the driver accepts, so a site or operator URL the driver rejects is only found when the container exits. Declare `url` in [version 2](#declaration-schemaversion-2) so Driver Hub refuses such a URL before deployment. If the driver does not declare these inputs, Driver Hub adds them. For a manually connected device, the operator enters both.

The simplest driver reads exactly these three variables. If the image reads them under other names or from files, say so:

- `nodeIdInput` names the input that carries the node ID. It must be a non-secret `string` input without a `default`. Use it only if the node ID is not bound to `VIDEOIPATH_NODE_ID`.
- `videoIPathInputs` is `{"url": "<input name>", "token": "<input name>"}`; either key is optional. `url` must name a non-secret string input and `token` a secret string input. Neither may be the node-ID input, nor bound to `VIDEOIPATH_NODE_ID` or to the other role's variable. No other input may be bound to that role's variable (`VIDEOIPATH_URL` or `VIDEOIPATH_TOKEN`).

**Secrets.** For a `secret` input the operator never enters the value. They enter the name of a key (`^[A-Za-z_][A-Za-z0-9_]{0,127}$`) in the Nomad Variable `nomad/jobs/driverhub-<node UUID>`. Nomad renders the value into the declared environment variable or read-only file when the task starts. Read secrets from that variable or file at start-up, and never log them.

### Device labels in VideoIPath (optional)

The Hub display name identifies the instance in Driver Hub. The node UUID identifies the device across connections. The root `label` in the driver's `get_structure` response is the device name it advertises to VideoIPath. Editing the Hub display name does not change that response.

If operators need to choose the advertised name, declare an ordinary optional, non-secret string input. For example, the Rust driver uses:

```json
{"name": "deviceLabel", "type": "string", "required": false, "minLength": 1, "default": "External Driver API Example", "env": "DRIVER_DEVICE_LABEL", "description": "Device label advertised to VideoIPath after restart. Changing it keeps the same node ID."}
```

Read the value at startup and use it for `get_structure.data.label`. Preserve your existing label when the input is omitted, including when that label comes from the physical device. Keep the node UUID and structure IDs stable across renames. `deviceLabel` and `DRIVER_DEVICE_LABEL` are example names; Driver Hub does not fill them from its display name. Document the label source and when a change takes effect.

### Declaration `schemaVersion` 2

> **Driver Hub reads version 2. Older Driver Hub releases refuse it**, both in a published release and when building from source. If sites you support may still run an older Driver Hub, keep a version 1 release available for them. Move a driver to version 2 only in a **new** driver version: never change the assets of an existing one. The [shared fixtures](schemas/tests/) define the rules and reason codes that this repository and Driver Hub both apply; change them only together.

Version 1 can say that an input is a non-empty string, but not that the driver accepts only `wss://` URLs, or only five log levels. Version 2 lets a driver declare those rules for one input at a time, so Driver Hub can check each value before deployment and before reserving a token, whether the value came from the operator, the site or a default. It is [version 1](#declaration-driver-configjson) with `"schemaVersion": 2` and two more input properties:

| Field | Rule |
| --- | --- |
| `url` | Optional. Non-secret `string` inputs only. The value must be an absolute URL in [canonical form](#url-values) that meets these keys:<br>`schemes` (required): a non-empty list of distinct lowercase schemes, such as `["wss"]`.<br>`path` (optional): the exact path, such as `/x-driver/v1`. Omit it to accept any path.<br>`allowCredentials`, `allowQuery`, `allowFragment` (all required booleans): whether the value may contain userinfo (`user@`), a `?` or a `#`. There are no implied defaults. |
| `enum` | Optional. Non-secret `string` inputs only. A non-empty list of distinct, non-empty strings. The value must equal one of them exactly: case-sensitive, never trimmed. |

An input has `url` or `enum`, not both. Each `enum` choice must be within `minLength` and `maxLength`, and a `default` must satisfy `enum` and `url` as well as the bounds. Unknown keys (including misspellings such as `shemes`) and unknown schema versions are refused.

**Missing means not declared.** An input without `url` or `enum` is unconstrained as far as Driver Hub knows: that does not mean every scheme, or plain-text connections, are supported. Driver Hub does not infer rules from input names or descriptions, and the same rules apply to every input whatever it is called. Declare what the driver's own configuration parser accepts, input by input: a VideoIPath backend URL and a device URL in the same driver can accept different schemes.

#### URL values

A URL value is accepted only in canonical form, the form a URL parser reads without repairing anything. The rules fit in a few lines of any language, and a value they accept is read the same way by WHATWG URL parsers such as Rust's `url` crate, so a driver never sees a different URL than Driver Hub checked:

1. Printable ASCII (`!` to `~`) only, with no `\`. Spaces, tabs, line breaks and non-ASCII characters are refused; write an internationalized host name as `xn--` labels.
2. `<scheme>://<authority><path>[?<query>][#<fragment>]`. The scheme starts with a letter and is compared with `schemes` case-insensitively.
3. The authority is `[<userinfo>@]<host>[:<port>]`. Any `@` counts as userinfo, even with nothing before it. The host is a name made of `A-Z a-z 0-9 . _ ~ -`, a dotted-quad IPv4 address, or a bracketed IPv6 address without a zone. A host whose last label is a number must be a valid dotted quad. The port, if present, is 0 to 65535.
4. The path is compared with `path` character for character: case-sensitive, with no percent-decoding and no resolution of `.` or `..`. An empty path is not `/`. Declare `path` in the same form: starting with `/`, no dot segments (also not `%2E`), and percent-escapes in uppercase hex.
5. A `?` or `#` is present even when nothing follows it.

A value that is not canonical gets `url_invalid` and no other URL reason. Otherwise every rule it breaks is reported: `url_scheme`, `url_credentials`, `url_path`, `url_query`, `url_fragment`. These, `not_in_enum`, `too_short`, `too_long`, `below_minimum`, `above_maximum` and `wrong_type` are the reason codes Driver Hub reports to operators; the [value fixtures](schemas/tests/driver-config-values.cases.json) define each one. The host is not looked up or compared with anything.

A VideoIPath registration URL is the **base** URL, without a query. The driver adds its own stable `node_id` when it opens the socket, so declare `"allowQuery": false` for it.

#### Examples

A backend URL that must be `wss://<host>/x-driver/v1`:

```json
{"name": "videoipathUrl", "type": "string", "required": true, "env": "VIDEOIPATH_URL",
 "description": "VideoIPath registration endpoint, wss://<host>/x-driver/v1. The driver adds node_id itself.",
 "url": {"schemes": ["wss"], "path": "/x-driver/v1", "allowCredentials": false, "allowQuery": false, "allowFragment": false}}
```

A device URL for a driver that genuinely supports both encrypted and plain-text device connections, and was tested with both. List both schemes only when that is true:

```json
{"name": "deviceUrl", "type": "string", "required": true, "env": "DEVICE_URL",
 "description": "Device control endpoint. ws:// only on an isolated control network.",
 "url": {"schemes": ["wss", "ws"], "path": "/api", "allowCredentials": false, "allowQuery": false, "allowFragment": false}}
```

An enumerated setting:

```json
{"name": "logLevel", "type": "string", "required": false, "default": "info", "env": "DRIVER_LOG_LEVEL",
 "enum": ["trace", "debug", "info", "warn", "error"]}
```

#### Driver requirement or site prerequisite

Declare only what the driver itself requires of a value: something its parser checks, which is true at every site. Whether a value works at a particular site is a **site prerequisite**. Document it in the driver's README, and do not encode it in the declaration:

| Driver requirement: declare it | Site prerequisite: document it |
| --- | --- |
| The scheme is `wss` | The host name resolves in the site's DNS |
| The path is `/x-driver/v1` | The site trusts the CA that signed the server's certificate (for example, through a CA-bundle input) |
| No credentials, query or fragment | A listener is reachable on that host and port from the Nomad clients |
| The log level is one of five words | The firewall allows the outbound connection |

A site policy, such as "plain text only on an isolated network", is not a driver requirement either. If the driver accepts `ws://`, declare it, and put the policy in the input's `description` and the README.

#### Prove the declaration against the parser

A declaration is only useful if it matches the parser. Add `tests/declared-values.json` to the driver directory: cases that each name an input, a value, whether the declaration accepts it (`declared`) and whether the driver's configuration parser accepts it (`parser`), with every other input valid. `python3 -m unittest discover -s tools/tests` checks the `declared` verdicts against `driver-config.json`. Add a test to the driver's own suite that runs every case through its real configuration parser and checks `parser`. Every input with `url` or `enum` needs at least one accepted and one rejected value. The verdicts may differ in two ways only:

- `declared` false and `parser` true, with a `note`: the declaration is stricter, for example because it requires canonical form.
- `declared` true and `parser` false, with `undeclared` naming the rule: the parser checks something version 2 cannot express, such as a relation between two inputs. List every such rule, so the gap is visible to reviewers and to Driver Hub's maintainers.

The Rust example's [declared-values.json](../examples/rust_example/tests/declared-values.json) and [declared_values.rs](../examples/rust_example/tests/declared_values.rs) show the pattern, including the rules its declaration cannot express.

**Who checks what.** This repository checks that declarations are well formed and truthful, and ties each one to an immutable release by its SHA-256. Driver Hub reads version 1 and version 2, validates effective values before deployment or token reservation, shows the messages, and decides what to do about undeclared capabilities.

### Runtime

- **One instance per device.** Each device runs exactly one instance of the image: a Nomad job with count 1, pinned by digest. It is stopped when an operator asks.
- **Replacement.** If its machine loses contact for 30 seconds, Nomad stops that instance and starts a replacement on another machine with the same node ID. VideoIPath lets a newer session with the same node ID replace the older one. The driver must tolerate both being replaced and replacing; a lock file on one machine cannot prevent the other instance.
- **Stopping.** Driver Hub stops every driver task with SIGTERM and kills it 5 seconds later (`kill_signal = "SIGTERM"`, `kill_timeout = "5s"`). Handle SIGINT the same way. Close the VideoIPath session and release the device well within those 5 seconds. Nomad's Docker driver starts no init process by default, so the driver may run as PID 1 and must install its own signal handlers.
- **Resources.** Fixed at 500 MHz CPU and 256 MiB memory.
- **Fresh containers.** Every restart, update or move starts a fresh container. No volume is mounted except declared `file` inputs, so nothing written inside the container survives. Rebuild state from VideoIPath and the device.
- **Network.** Outbound connections only (VideoIPath and the device), apart from the declared HTTP health endpoints. The image's default `ENTRYPOINT`/`CMD` must start the driver.
- **File system.** The container may run with a read-only root file system. Anything the driver writes must go to a path that works without a volume, such as a directory the image owns or a temporary file system. The image should not run as root.

### Monitoring (`controlHealth`)

Declare `"controlHealth": {"port": <1-65535>, "path": "<path>"}` to let Driver Hub report whether the driver is connected. The path matches `^/[A-Za-z0-9_/-]*$` and contains no `//`.

- Driver Hub registers a Nomad HTTP check named `driver-communication`. It sends `GET <path>` to the port every 10 seconds, with a 2-second timeout. Listen on that port on all interfaces inside the container, over plain HTTP; Driver Hub maps a host port to it.
- Answer 2xx only while the authenticated VideoIPath session is established **and** communication with the device works. Driver Hub then shows "driver reports connected". Otherwise answer non-2xx. A live process alone is not enough.
- A result older than 30 seconds, or no single current instance, counts as unknown. Without `controlHealth`, communication shows as *not observable*; the driver is still deployable.
- Neither health endpoint establishes VideoIPath Inventory membership or topology placement.
- The endpoint must not expose secrets, issue device commands or require authentication.
- Driver Hub always checks the declared port. If an input makes the port configurable, its `default` must be the declared port; fixing it with equal `minimum` and `maximum` prevents a mismatch.

### Device connection (`deviceHealth`)

If the driver can tell whether it has contact with the device, it can report that to Driver Hub's **Device connection** column. This is optional in both declaration versions and supported by Driver Hub since v0.1.0. Omit it for simulated devices or protocols with no feedback. A release without it remains deployable and shows **Not supported by this release**.

Declare the endpoint in `driver-config.json`, for example `"deviceHealth": {"port": 8080, "path": "/device"}`. It works with or without `controlHealth`. Both use the same port and path rules; if they share a port, give them different paths. Listen on all interfaces inside the container. Nomad sends a plain HTTP `GET` every 10 seconds with a 2-second timeout. The handler needs no authentication and must not send device commands.

Report what the **device protocol** tells the driver: for example, a recent successful status read, an acknowledged exchange, or loss of an established session. Use the device's normal polling or session state and document when it expires. Losing the VideoIPath session alone must not change this result.

| Device evidence | Endpoint response | Driver Hub displays |
| --- | --- | --- |
| Contact confirmed | HTTP `200` (Nomad discards the body) | Connected |
| Contact confirmed, with details | HTTP `203` with `{"state":"connected","lastExchangeAt":"2026-11-30T10:15:00Z"}` | Connected |
| Driver confirmed loss of contact | HTTP `503` with `{"state":"disconnected","detail":"Device session closed"}` | Disconnected |
| No evidence yet, for example during startup | HTTP `503` with an empty body | No recent result |

The `203` and explicit `503` JSON bodies may include `lastExchangeAt` (RFC 3339 time of the last successful device exchange) and a short operator-facing `detail`. Keep the body within 2 KiB and free of secrets. A failed HTTP probe, malformed report, result at least 30 seconds old, or absence of a single current running allocation gives Hub no usable device result. To verify independence, interrupt only the VideoIPath connection: if device reads still succeed, **Device connection** should stay **Connected** while the **Combined driver check** fails.

### Updates and rollback

- Driver Hub suggests the newest stable version of the same `driverId`, compared numerically by SemVer. A stable release beats a prerelease of the same core version. Local builds are never suggested as outdated.
- An update keeps the node ID and the current values, and validates them against the new version's declaration. A version that adds a required input without a default is refused until the operator enters a value. When the operator edits values for the new version, inputs it no longer declares are dropped.
- Rollback restores the previous version with the values saved with it.

So keep input names and bindings stable across versions, add new inputs as optional with defaults where possible, and never reuse a version number or change a published release's assets.

### Building from source

Driver Hub can build a driver itself, without a release. It builds `https://github.com/VideoIPath/VideoIPath_External_Drivers.git#<commit>:<directory>` with Docker Buildx for `linux/amd64` or `linux/arm64`, with a 30-minute limit.

- `<directory>` matches `^(Drivers|examples)(/[A-Za-z0-9_-][A-Za-z0-9_.-]*)+$`. A `Dockerfile` must be at its root and must build with that directory as the whole build context, so it cannot copy files from outside it.
- `<directory>/driver-config.json` at that commit is used, unless the operator supplies one.
- The result becomes version `0.0.0-local.<uuid>` of the chosen `driverId`.

### Using a VideoIPath site’s private CA with DriverHub

When a VideoIPath site presents a certificate issued by its own private CA, Driver Hub can supply that site's public CA to the driver. A release opts in to this; nothing happens unless the driver and its declaration both support it. The [Rust example](../examples/rust_example/README.md) `rust-example:0.4.0` is the worked example.

**SPEC-23 versus this convention.** SPEC-23 defines the secure WebSocket connection to VideoIPath. It does not define `VIDEOIPATH_CA_BUNDLE` and does not prescribe how trusted CAs are supplied. `VIDEOIPATH_CA_BUNDLE` is a Driver Hub convention that a release can opt in to.

The opt-in has two parts. Neither is sufficient on its own: code without the declaration never receives a bundle, and a declaration without the code makes Driver Hub supply a file the driver ignores, so the TLS handshake fails.

**1. Driver code.**

- If `VIDEOIPATH_CA_BUNDLE` is set, treat its value as the path to a readable public CA PEM bundle and use it to configure the TLS client that connects to VideoIPath.
- Keep certificate-chain and hostname/IP verification enabled. The bundle changes which roots are trusted, not whether the server is verified.
- If the file is unreadable, contains no certificates or is otherwise invalid, report a configuration error and do not connect. Never fall back to insecure TLS or to skipping verification.
- If the variable is unset, keep the driver's normal verified TLS behavior.

In `rust-example:0.4.0`, [config.rs](../examples/rust_example/src/config.rs) rejects a value that is not an absolute path to a file, and [tls.rs](../examples/rust_example/src/tls.rs) loads the PEM certificates into an otherwise empty `rustls` root store; an unreadable file, a parse error or an empty bundle is a `ConfigError`. Without the variable it loads the system trust store. `rustls` always verifies the chain and the host name or IP address in `VIDEOIPATH_URL`; the example has no option to disable that.

**2. Release metadata.** Declare the path as an optional, non-secret `string` input in `driver-config.json`, inside the `inputs` array:

```json
{
  "name": "caBundle",
  "type": "string",
  "required": false,
  "env": "VIDEOIPATH_CA_BUNDLE",
  "description": "Path to a readable public CA PEM bundle for the VideoIPath TLS connection. Omit to use the runtime's normal trust store."
}
```

Give it no `default` and do not mark it `secret`: the value is a path, and the bundle holds only public certificates. The [rust-example declaration](../examples/rust_example/driver-config.json) uses this binding with its own description.

**What the operator sees.** When the operator selects a site connection with a custom CA in the Driver Hub wizard, Driver Hub selects that site's public CA, and Nomad renders it as a read-only file inside the allocation. `VIDEOIPATH_CA_BUNDLE` then contains the allocation-local path to that file, not the PEM contents and not a path on the manager host. As a developer you do not hard-code a path, bundle a site certificate in the image, or integrate with Nomad.

A rescheduled allocation receives the same CA snapshot. After the site's CA is rotated, an explicit deployment update picks up the new bundle; running instances keep the snapshot they started with.

**Compatibility.** A driver can conform to SPEC-23 without supporting this Driver Hub feature. If the selected site requires custom trust and the release does not declare a compatible input, Driver Hub rejects the deployment before assigning a token.

### Driver Hub checklist

A driver is fully supported by Driver Hub when all of these hold. `python3 tools/validate-driver.py directory Drivers/<Vendor>/<Driver>` checks the directory name, the `Dockerfile`'s presence and the declaration; the rest needs a review or a test run.

- [ ] The driver lives in `Drivers/<Vendor>/<Driver>`, using only letters, digits, `_`, `-` and `.`, with no name starting with `.`.
- [ ] A `Dockerfile` at the directory root builds with only that directory as context, within 30 minutes, for every platform you support (`linux/amd64`, `linux/arm64`).
- [ ] `driver-config.json` sits next to the `Dockerfile` and declares every input the driver reads, using only the properties in the [table above](#declaration-driver-configjson), with defaults within their bounds and unique names and bindings.
- [ ] The driver takes its node ID from `VIDEOIPATH_NODE_ID` and its VideoIPath endpoint and token from `VIDEOIPATH_URL` and `VIDEOIPATH_TOKEN`, or declares `nodeIdInput` and `videoIPathInputs`. It uses the URL exactly as given (`wss://<host>/x-driver/v1`).
- [ ] Secrets are declared `secret: true` without a default, read from their variable or file at start-up, and never logged.
- [ ] The image's default `ENTRYPOINT`/`CMD` starts the driver, as a non-root user.
- [ ] The driver works in a fresh container with no volume and a read-only root file system, within 500 MHz CPU and 256 MiB memory, and rebuilds its state from VideoIPath and the device.
- [ ] It makes outbound connections only, apart from declared HTTP health endpoints.
- [ ] It tolerates being replaced by, and replacing, another instance with the same node ID.
- [ ] SIGTERM and SIGINT close the VideoIPath session and release the device, and the process exits well within 5 seconds, also when it runs as PID 1.
- [ ] Recommended: `controlHealth` is declared. The endpoint answers plain HTTP `GET` on all interfaces within 2 seconds, and answers 2xx only while the VideoIPath session is authenticated and the device is reachable. It needs no authentication, exposes no secrets and issues no device commands.
- [ ] If the release declares `deviceHealth`, its response reflects device-protocol contact independently of the VideoIPath session. The README describes the evidence for contact, loss of contact and no result.
- [ ] A new version keeps input names and bindings, and adds new inputs as optional with defaults where possible.
- [ ] Every string input that accepts only some URLs or some words declares `url` or `enum` ([`schemaVersion` 2](#declaration-schemaversion-2)), and `tests/declared-values.json` shows that the declaration agrees with the parser.
- [ ] For a release: the tag is `drivers/<driverId>/v<version>`, all four assets are on the same release, which is created as a draft first, and `python3 tools/validate-driver.py release <assets-directory> --tag <tag>` passes.
