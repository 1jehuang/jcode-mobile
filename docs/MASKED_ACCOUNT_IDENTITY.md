# Authentication in the composer footer

The left side identifies the inference runtime and the machine running tools.
A purple ink cloud represents Serverless. A laptop can run tools while the
inference runtime is Serverless.

With the keyboard closed, the right side shows the model, optional reasoning
effort and the authentication method. The method comes from the Cloud session
or the selected live computer's own context, never from the phone login.
`OAuth` and `API key` identify known methods. Missing or unfamiliar values show
`Account`. The footer, its accessibility labels and its tap details never show
an email address, even a masked one.

The protocol still accepts `account_masked_email` from compatible servers.
No server upgrade is required to hide it in the footer. **Accounts & limits**
is a separate view that can use masked identities to distinguish accounts.
