# Security

## Reporting a problem

Keep sensitive details private. Leave identifying information, logs and attachments out of public issues and pull requests.

Open the affected repository’s **Security** tab and choose [**Report a vulnerability**](https://github.com/Real-Fruit-Snacks/amazon-order-sync/security/advisories/new) if it’s available. Otherwise, [request a private contact](https://github.com/Real-Fruit-Snacks/.github/issues/new?template=contact.yml). That request is public, so leave out the details.

Once you have a private channel, include the version, operating system, browser and steps using fictional orders. Leave out your configuration, signed-in profile, order numbers, screenshots with personal details and API keys.

Expect an acknowledgement within seven days. Once the issue is confirmed, the maintainer will explain the planned fix or mitigation. Only the latest release is supported.

## Data handling

The server listens on `127.0.0.1`. It checks the requested host and browser origin. The local dashboard, extension with its fixed ID, and local tools without a browser origin can access the archive. Keep the port local and use a trusted operating system account.

Order notes, cached images, exports and logs can contain private information. The scheduled browser profile holds a signed-in Amazon session. Keep the profile and configuration private. Uninstalling the program leaves this data in place.

Sync connects to Amazon. The app also retrieves product images. Configuring a Gemini key enables external review drafts. A request may contain the product name, brand, listing features, up to three public reviews and up to three of your own posted reviews as writing samples. The [guide](docs/guide.md#security-model) explains the settings.
