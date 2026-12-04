# Confidential stablecoin card payments

Users fund the private card balance with USDC and pay by card from that balance. The user authorizes the app to spend private USDC for card payments; delegation itself moves no funds. The app moves funds into a per-user private escrow at payment time and returns excess funds to the private card balance. The app consolidates user payments in one private escrow, then withdraws USDC to the card provider's public token account in batches.

## Table of contents

- [Glossary](#glossary)
- [Flows](#flows)
  - [Delegation setup](#delegation-setup)
  - [Settlement flow](#settlement-flow)
- [On-chain programs](#on-chain-programs)
  - [Cards delegation program](#cards-delegation-program)
  - [Cards escrow program](#cards-escrow-program)

## Glossary


| Term                        | Type              | Definition                                                                                                                                                           |
| --------------------------- | ----------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Card provider               | Service           | Provides card payment infrastructure and receives public USDC for settlement. Rain is an example.                                                                    |
| App                         | Application       | A wallet or other app that offers card payments and settles with the card provider. Solflare is an example.                                                          |
| User                        | Cardholder        | Funds the private card balance and pays by card.                                                                                                                     |
| Private balance             | USDC balance      | The sum of the user's USDC UTXO amounts, available to fund the private card balance.                                                                                 |
| Delegation                  | Permission        | The user's authorization for the app to spend private USDC for card payments. Delegation itself moves no funds.                                                      |
| Per-user private escrow     | Escrow            | Funds held in the user's escrow UTXOs until the amounts to settle or return are known.                                                                               |
| Consolidated private escrow | Escrow            | Funds held in settlement UTXOs from multiple users before batch settlement to the card provider.                                                                     |
| Authorization               | Decision          | The app's approval or rejection of a card payment requested by the card provider.                                                                                    |
| Hold                        | Amount            | Funds reserved in the per-user private escrow for a card payment.                                                                                                    |
| Batch                       | Group of payments | User payments grouped for settlement to the card provider.                                                                                                           |
| Settlement                  | Transfer          | The public USDC withdrawal from the consolidated private escrow to the card provider's public token account.                                                         |
| UTXO                        | Private state     | An unspent transaction output. Its hash is recorded in the state Merkle tree; it is not a separate Solana account.                                                   |
| User UTXO                   | UTXO              | Private USDC owned by the user.                                                                                                                                      |
| Private wallet PDA          | PDA               | Serves as the delegate and owns the user's balance UTXOs.                                                                                                            |
| Per-user escrow PDA         | PDA               | Owns one user's escrow UTXOs, so only the cards escrow program can spend them.                                                                                       |
| Escrow UTXO                 | UTXO              | Private USDC owned by the per-user escrow PDA.                                                                                                                       |
| Consolidated escrow PDA     | PDA               | Owns the settlement UTXOs before USDC is withdrawn to the card provider.                                                                                             |
| Settlement UTXO             | UTXO              | Private USDC owned by the consolidated escrow PDA.                                                                                                                   |
| Card provider USDC account  | SPL token account | The public token account that receives USDC settlement withdrawals.                                                                                                  |
| Cards delegation program    | Solana program    | Checks that the user signs withdrawals or the permitted app signs card payments within the delegation UTXO's allowance. Signs the SPP CPI as the private wallet PDA. |
| Cards escrow program        | Solana program    | Verifies each escrow instruction's proof and signs the SPP CPI as the owning escrow PDA.                                                                             |
| App backend                 | Server            | Signs and submits the app's card-payment transactions.                                                                                                               |
| SPP                         | Solana program    | The shielded pool program of Solana Privacy Rings (SPR). Verifies its transaction proofs and executes UTXO transfers.                                                |
| Private card balance        | USDC balance      | The sum of the user's balance UTXO amounts, available for card payments or withdrawal by the user.                                                                   |
| Balance UTXO                | UTXO              | Private USDC owned by the private wallet PDA.                                                                                                                        |
| Delegation UTXO             | Data UTXO         | Owned by the private wallet PDA. Records the user, permitted app, remaining allowance, and refund destination; holds no funds.                                       |
| Payment UTXO                | Data UTXO         | Owned by the per-user escrow PDA. Records one card payment's terms and remaining hold; holds no funds.                                                               |
| Allowance                   | Amount            | Remaining USDC the app may move from the private card balance into payment escrow.                                                                                   |
| Revocation                  | Action            | The user disables the app's permission for future charges. Funds already held remain in payment escrow.                                                              |
| PDA                         | Solana address    | A program-derived address. The program can sign for it during a CPI.                                                                                                 |
| CPI                         | Program call      | A cross-program invocation: one Solana program calls another in the same transaction.                                                                                |
| Data UTXO                   | UTXO              | A UTXO that includes application data.                                                                                                                               |
| Refund destination          | Shielded address  | The private wallet PDA's shielded address, which receives funds returned from payment escrow and app-funded refunds.                                                                        |


## Flows

### Delegation setup

1. **Fund.** The user transfers USDC from their private balance into balance UTXOs owned by their private wallet PDA.
2. **Request.** The user requests a delegation transaction from the app backend.
3. **Prepare.** The app backend builds the transaction that sets the permitted app, allowance, and refund destination.
4. **Authorize.** The user checks the terms, signs, and submits. The cards delegation program creates the delegation UTXO; this step moves no funds.
5. **Revoke.** The user signs a transaction that replaces the delegation UTXO with zero allowance. Funds already held remain in payment escrow.

**Before each payment:** Delegation is stored in the delegation UTXO. The app backend reads the current unspent delegation UTXO and balance UTXOs. The permitted app must match, and spendable USDC is the lower of the private card balance and remaining allowance.

### Settlement flow

1. **Hold.** The app backend prepares and signs the hold transaction; both card programs authorize one SPP transaction that moves USDC from balance UTXOs into escrow UTXOs, creates or updates the payment UTXO, reduces the delegation UTXO's allowance, and returns change as balance UTXOs. For an existing payment, a hold increase consumes and replaces its payment UTXO, transfers only the increase, and reduces allowance by that increase.
2. **Authorize.** The app approves only after the hold transaction reaches `confirmed` within the card provider's authorization deadline. A declined payment's confirmed hold is returned to the refund destination as balance UTXOs.
3. **Complete.** The card provider reports the final amount. The cards escrow program returns excess as balance UTXOs and updates the payment UTXO; a shortfall requires another charge within the available private card balance and allowance.
4. **Consolidate.** For completed, unpaid payments, the cards escrow program spends the payment UTXOs and their escrow UTXOs. It creates settlement UTXOs owned by the consolidated escrow PDA.
5. **Settle.** The app backend submits a batch withdrawal. The cards escrow program signs as the consolidated escrow PDA, and SPP spends settlement UTXOs to transfer public USDC into the card provider USDC account.

#### After authorization

1. **Reversed.** The app records the reversal without an immediate on-chain transfer. At settlement, the app backend returns the held funds from the per-user private escrow to the refund destination as balance UTXOs.
2. **Refund after payment.** The app backend funds the refund from the app's own private USDC balance and transfers it to the refund destination as balance UTXOs. The user's payment escrow is not charged.

#### Properties

**Functional**

1. Delegation and payment UTXOs hold state; balance, escrow, and settlement UTXOs hold USDC.
2. Hold creation and increases are atomic: the funds and state changes succeed together, or neither succeeds.
3. Retries must not create duplicate holds.
4. Revocation blocks future charges while existing holds remain in escrow.

**Privacy**

1. All private transfers use the Default Ring's encrypted transfer format. Individual amounts, balances, allowance, and payment state remain private from public observers.
2. UTXO owners, signers, PDA addresses, timing, UTXO hashes and ciphertexts, and public batch withdrawals remain visible.

#### Who sees what

The user and app derive viewing and nullifier keys for the private wallet PDA and per-user escrow PDA with SPR's [PDA key derivation](https://github.com/helius-labs/zolana/blob/98a495b469672583a34234bcfd2f1fb90399a698/docs/spec.md#pda), using X25519 and HKDF-SHA256. Neither party shares its own viewing secret. The app alone holds the consolidated escrow PDA's keys. Encrypt each output, including its application data, to its owner's viewing key.


| Actor           | Intended visibility in the private flow                                                                                                                                                                                                          |
| --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| User            | Their private balance, private card balance, delegation and allowance, payment holds, and returned funds.                                                                                                                                        |
| App backend     | Balance UTXOs and delegation and payment state used to build proofs; card-payment amounts, holds, returns, and consolidated settlement amounts. It does not receive the user's separate private-balance viewing key.                             |
| Card provider   | Card-payment details exchanged with the app, including requested and final amounts, and the public USDC batch amount and receiving account.                                                                                                      |
| Public observer | UTXO owners, transaction signers, PDA addresses, timing, UTXO hashes and ciphertexts, and the public USDC batch amount and receiving account. Individual private amounts, balances, allowance, and payment state are not published in plaintext. |


Viewing access is separate from spending authority. Revocation disables future charges; it does not remove access to existing viewing keys. Access to consolidation outputs through transaction viewing keys, and private inputs supplied to any external prover, remain to be defined.

The private hold must reach `confirmed` within the provider's authorization deadline.

## On-chain programs

Two programs, both controlled by the app. Each instruction requires the user's or app backend's signature, as specified below.

### Cards delegation program

**Accounts:** A per-user private wallet PDA serves as the delegate and owns the balance UTXOs and delegation UTXO.

**Limits:** Spendable USDC is the lower of the private card balance and remaining allowance, subject to the app's backend checks.


| Instruction — proposed name  | Signer      | Effect                                                                                                                                                                                                    |
| ---------------------------- | ----------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `set_delegation`             | User        | Creates or replaces the delegation UTXO with the permitted app, allowance, and refund destination.                                                                                                        |
| `transfer_tokens(amount)`    | App backend | Moves the initial hold or hold increase from balance UTXOs into escrow UTXOs, creates or replaces the payment UTXO, reduces the allowance by the transferred amount, and returns change as balance UTXOs. |
| `withdraw_available(amount)` | User        | Moves available funds from balance UTXOs into user UTXOs.                                                                                                                                                 |
| `revoke_delegation`          | User        | Replaces the delegation UTXO with zero allowance, blocking further charges.                                                                                                                               |


### Cards escrow program

**Accounts:** A per-user escrow PDA owns the escrow UTXOs and payment UTXOs. A consolidated escrow PDA owns the settlement UTXOs.


| Instruction — proposed name | Signer      | Effect                                                                                                                                |
| --------------------------- | ----------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| `withdraw_to_user`          | App backend | Returns excess, a declined payment's confirmed hold, or a reversed payment's hold at settlement to the refund destination as balance UTXOs; updates or closes the payment UTXO. |
| `consolidate`               | App backend | Spends completed payments' escrow UTXOs and payment UTXOs; creates settlement UTXOs owned by the consolidated escrow PDA.             |
| `settle`                    | App backend | Withdraws a batch of public USDC from settlement UTXOs to the card provider USDC account.                                             |


Hold creation and increases involve both programs: the cards delegation program authorizes spending the balance and delegation UTXOs, and the cards escrow program authorizes creating or replacing the payment UTXO. Both authorize the same atomic SPP transaction.

#### Payment UTXO

The remaining hold is the USDC amount currently reserved for the payment. A hold increase consumes and replaces this state UTXO with the requested total hold, preserving the payment's identity and other terms; the funds remain in escrow UTXOs.
