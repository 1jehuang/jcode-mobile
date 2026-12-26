# Authentication in the composer footer

The left side identifies the inference runtime and the machine running tools.
A purple ink cloud represents Serverless. A laptop can run tools while the
inference runtime is Serverless.

With the keyboard closed, the right side shows the model, optional reasoning
effort and the sign-in method (`OAuth` or `API key`). A new direct Cloud chat
gets its selected method from the gateway's runtime check before the first
message. An idle refresh can omit that selection without clearing it if the
session, provider and model still match. An actual serving receipt takes
precedence, including when Cloud switches accounts. A selection alone never
enables an API cost estimate.

Computer chats use only the selected live computer's report. While connecting,
or if a runtime cannot identify the method, the footer leaves it out. It never
guesses from the phone login or the model list. The footer, its accessibility
labels and its tap details never show an email address, even a masked one.

The protocol still accepts `account_masked_email` from compatible servers.
No server upgrade is required to hide it in the footer. **Accounts & limits**
is a separate view that can use masked identities to distinguish accounts.
