# Commercial License Terms — Template

> **This is a template, not legal advice.** It is a starting point for a commercial license for the taodb Commercial Edition. It has **not** been reviewed by counsel. Have a qualified lawyer review it before signing or relying on it. Sections in brackets like `[GOVERNING LAW]` are placeholders to be completed in the signed agreement.

> **Status:** document for v2.1.0 (released as tag `v2.1.0`, 2026-12-28; template only). No fees are currently being charged. A signed order form or license agreement (the "Agreement") prevails over this template.

**中文要点：** 本文件是商业许可条款**模板**，不构成法律意见，签署前请律师审阅。它只适用于 taodb Commercial Edition（`src/team.rs`、`src/license.rs` 及 `src/api/mod.rs`、`src/tenant/mod.rs` 中 team/share/license 代码路径）；**MIT Core 仍受 [LICENSE](LICENSE) 约束，本文件不改变它**。许可授予、范围（席位/团队数/期限）、限制（不得绕过许可校验、不得再分发许可密钥、不得移除许可提示）、付款/续期/终止、无担保、责任限制、适用法律与联系方式等待签署时填写。

## 1. Parties

This Commercial License Agreement (the "Agreement") is entered into between:

- **Licensor:** `[LICENSOR LEGAL NAME]`, `[ADDRESS]` ("Licensor", "we", "us"); and
- **Licensee:** `[LICENSEE LEGAL NAME]`, `[ADDRESS]` ("Licensee", "you").

Effective date: `[EFFECTIVE DATE]`.

## 2. Background and Relationship to the MIT Core

2.1 taodb consists of (a) the **Core**, licensed under the MIT License in the repository's [LICENSE](LICENSE) file, and (b) the **Commercial Edition**, which comprises `src/team.rs`, `src/license.rs`, and the team/share/license code paths in `src/api/mod.rs` and `src/tenant/mod.rs` (together with any associated Commercial Edition documentation or materials provided by Licensor), as described in [COMMERCIAL.md](COMMERCIAL.md).

2.2 **This Agreement governs the Commercial Edition only.** It does not modify, restrict or replace the MIT License for the Core. Your rights to the Core remain governed solely by the MIT License. Nothing in this Agreement limits any right you have under the MIT License with respect to the Core.

2.3 If the Commercial Edition is distributed in the same repository as the Core, the files and paths identified as Commercial Edition (or otherwise marked as commercial) are licensed under this Agreement and not under the MIT License.

2.4 This Agreement does not grant any rights in the taodb name, logo or other trademarks, except as necessary to exercise the license granted in Section 3. `[TRADEMARK POLICY / LINK IF ANY]`

## 3. License Grant

3.1 Subject to the terms of this Agreement, including payment of the applicable fees and compliance with the scope and restrictions below, Licensor grants Licensee a **non-exclusive, non-transferable, non-sublicensable, worldwide** license, during the Term, to:

(a) install, execute and use the Commercial Edition for Licensee's internal business purposes; and

(b) reproduce the Commercial Edition solely as necessary for such use (including backups and deployment within Licensee's own infrastructure).

3.2 The license is granted for the **plan** identified in the Order (Community, Team or Enterprise). Community use of the Core requires no license under this Agreement. The Commercial Edition features available to Licensee are those of the purchased plan, subject to the license key issued by Licensor.

3.3 **Open-source components.** The Commercial Edition may include or be distributed with Core components licensed under the MIT License or other third-party licenses. Those components remain under their own licenses; nothing in this Agreement limits rights under those licenses. `[THIRD-PARTY NOTICES]`

## 4. Scope: Seats, Teams, Term and Deployment

4.1 **Seats.** The license permits up to the number of **seats** stated in the Order (or in the license key) to be counted as members of any one team by the taodb server (the team owner is included; updating an existing member's role does not consume an additional seat). For a `team` plan where the Order is silent, the default is **25 seats**. For an `enterprise` plan where limits are omitted from the license key, seats are unlimited. `[CONFIRM SEAT DEFINITION WITH COUNSEL]`

4.2 **Teams.** The license permits up to the number of **teams** stated in the Order (or in the license key), counted as the total number of teams under the licensed data root. For a `team` plan where the Order is silent, the default is **10 teams**. For an `enterprise` plan where limits are omitted, teams are unlimited.

4.3 **Term.** The Term begins on the Effective Date and continues for the period stated in the Order (`[TERM]`), unless renewed or terminated earlier as provided in this Agreement. If the license key has an expiry date, the license expires on that date unless renewed with a new key.

4.4 **Deployment.** The license covers `[NUMBER]` workspace(s) / data-root deployment(s) as stated in the Order. Each workspace is one self-hosted taodb deployment identified by its data root. Use beyond the licensed scope requires an additional or upgraded license.

4.5 **Affiliates.** `[OPTIONAL: Licensee's affiliates may use the license within the licensed scope, provided Licensee remains responsible for their compliance.]`

4.6 **Contractors.** `[OPTIONAL: contractors acting on Licensee's behalf may use the license within the licensed scope, provided they do not retain the Commercial Edition for their own purposes.]`

4.7 **Technical nature of the license.** License keys are verified offline. There is no activation server, no telemetry and no remote revocation. Licensee acknowledges that the license check is not a technical copy-protection measure and can be bypassed by modifying the software; Licensor does not warrant otherwise (see Section 10).

## 5. Restrictions

5.1 Licensee must not, and must not permit anyone else to:

(a) **bypass, disable, circumvent or tamper with** the license key checks, feature gates, seat/team limits or other licensing functionality of the Commercial Edition, including by modifying, rebuilding or patching the software, or by using a key not issued to Licensee;

(b) **redistribute, resell, sublicense, rent, lease, publish or otherwise make available** the Commercial Edition or any license key to any third party, except as expressly permitted in Section 3 or the Order;

(c) **remove, obscure or alter** any copyright, license, proprietary or attribution notices in the Commercial Edition (notices in MIT Core files are governed by the MIT License);

(d) **reverse engineer, decompile or disassemble** the Commercial Edition, except to the extent expressly permitted by applicable law that cannot be varied by contract;

(e) use the Commercial Edition to build a competing commercial product or managed service, or for OEM/embedding, without a separate written OEM agreement with Licensor;

(f) share license keys outside the licensed scope, or use a license key issued for a different licensee, plan, term or limit.

5.2 **Key confidentiality.** License keys are confidential to Licensee and Licensor. Licensee is responsible for keeping its keys secure and for activities under its keys. Licensee must notify Licensor promptly of any unauthorized use it becomes aware of.

5.3 **Reservation of rights.** Licensor reserves all rights not expressly granted in this Agreement. No implied licenses are granted, except those that cannot be excluded under applicable law.

## 6. Fees, Payment and Taxes

6.1 **Fees.** Licensee shall pay the fees stated in the Order (`[FEES, CURRENCY, BILLING FREQUENCY]`) in accordance with the payment terms stated there (`[PAYMENT TERMS, e.g. net 30 days]`). No fees are currently collected under this template until an Order is signed.

6.2 **Renewal.** Unless the Order states otherwise, the license does not renew automatically. Renewal fees and terms will be agreed in writing before the end of the then-current Term. `[AUTO-RENEWAL: IF DESIRED, SPECIFY NOTICE PERIOD AND PRICE ESCALATION]`

6.3 **Late payment.** `[OPTIONAL: overdue amounts may accrue interest at X% per month or the maximum permitted by law, and Licensor may suspend the license after Y days' written notice.]`

6.4 **Taxes.** Fees are exclusive of applicable taxes, duties and withholdings, which Licensee is responsible for, except taxes on Licensor's net income. `[WITHHOLDING / VAT CLAUSE]`

6.5 **Refunds.** Unless the Order states otherwise or applicable law requires otherwise, fees are non-refundable. No refund policy is currently published; any refund terms must be stated in the Order before payment. `[REFUND POLICY TO BE DEFINED]`

## 7. Term, Expiry, Termination and Effects

7.1 **Expiry.** When the Term ends or the license key expires, Licensee's license under this Agreement ends. The software falls back to the community plan: Team features become unavailable, while the MIT Core and Licensee's personal data remain available. Expiry does not delete Licensee's data; the license is re-read on each call, so installing a renewed key restores the licensed features.

7.2 **Termination for breach.** Either party may terminate this Agreement if the other party materially breaches it and fails to cure the breach within `[30]` days after written notice. Licensor may suspend or terminate immediately for a breach of Section 5 (Restrictions) or non-payment.

7.3 **Termination for convenience.** `[OPTIONAL: either party may terminate for convenience on X days' written notice; prepaid fees are non-refundable unless the Order says otherwise.]`

7.4 **Effect of termination.** Upon termination, the license granted in Section 3 ends. Licensee must stop using the Commercial Edition and delete copies of it in its possession or control, except that (a) Core components remain under the MIT License, and (b) Licensee may retain copies required by law or for backup/archival purposes, which remain subject to this Agreement for as long as they are retained. Sections that by their nature should survive (including Sections 5, 8, 9, 10, 11 and 12) survive termination. `[CONFIRM SURVIVAL LIST WITH COUNSEL]`

7.5 **No data deletion by Licensor.** Licensor does not have access to Licensee's self-hosted data and cannot delete it. Licensee is responsible for its own backups and data retention.

## 8. Support and Services

8.1 Support, deployment assistance, training, SLA or roadmap commitments apply **only if and as expressly stated in the Order**. No support level, response time, uptime commitment or service level is provided by default. SSO/OIDC/SCIM, hosted cloud sync, compliance certifications, DPA and SLA are not offered as of the Effective Date.

8.2 Any professional services (for example private-deployment assistance) are provided on the terms stated in the Order or a separate statement of work, and are subject to `[SERVICES TERMS]`.

## 9. Ownership and Feedback

9.1 Licensor and its licensors retain all right, title and interest in the Commercial Edition, including all intellectual property rights. Licensee acquires only the license expressly granted in this Agreement.

9.2 Licensee's data, including memories, audit logs and configuration, belongs to Licensee. Licensor claims no rights in it. The software runs locally; Licensor does not receive Licensee's data. See [PRIVACY.md](PRIVACY.md).

9.3 If Licensee provides suggestions or feedback, Licensor may use it without restriction or obligation, provided it does not contain Licensee's confidential information. `[OPTIONAL: FEEDBACK CLAUSE]`

## 10. Warranty Disclaimer

10.1 **THE COMMERCIAL EDITION IS PROVIDED "AS IS" AND "AS AVAILABLE", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED**, including warranties of merchantability, fitness for a particular purpose, title, non-infringement, accuracy, or uninterrupted or error-free operation, to the maximum extent permitted by applicable law.

10.2 Without limiting Section 10.1, Licensor does not warrant that the Commercial Edition will meet Licensee's requirements, that license checks cannot be circumvented, that data will not be lost, or that the software is free of defects. Licensee is responsible for testing and for maintaining backups.

10.3 `[MANDATORY STATUTORY WARRANTIES: SOME JURISDICTIONS DO NOT ALLOW CERTAIN EXCLUSIONS; ADAPT AS REQUIRED.]`

## 11. Limitation of Liability

11.1 **TO THE MAXIMUM EXTENT PERMITTED BY APPLICABLE LAW, NEITHER PARTY WILL BE LIABLE FOR ANY INDIRECT, INCIDENTAL, SPECIAL, CONSEQUENTIAL, PUNITIVE OR EXEMPLARY DAMAGES, OR FOR LOSS OF PROFITS, REVENUE, DATA OR GOODWILL, ARISING OUT OF OR RELATING TO THIS AGREEMENT**, even if advised of the possibility of such damages.

11.2 **THE TOTAL AGGREGATE LIABILITY OF EACH PARTY UNDER THIS AGREEMENT WILL NOT EXCEED THE FEES PAID OR PAYABLE BY LICENSEE UNDER THIS AGREEMENT DURING THE `[12]` MONTHS PRECEDING THE EVENT GIVING RISE TO THE CLAIM.** `[OPTIONAL: CAP MULTIPLE / SUPER-CAP FOR INDEMNITY OR CONFIDENTIALITY BREACH.]`

11.3 Nothing in this Agreement limits or excludes liability that cannot be limited or excluded under applicable law (for example, fraud, wilful misconduct, or death/personal injury caused by negligence, as applicable).

## 12. Governing Law and Dispute Resolution

12.1 This Agreement is governed by the laws of `[GOVERNING LAW — JURISDICTION]`, without regard to conflict-of-law rules.

12.2 The courts of `[VENUE]` have exclusive jurisdiction over disputes arising out of or relating to this Agreement, unless the Order provides for arbitration under `[ARBITRATION RULES / SEAT]`. `[OPTIONAL: ESCALATION / NEGOTIATION PERIOD]`

12.3 `[EXPORT CONTROL / SANCTIONS CLAUSE, IF REQUIRED]`

## 13. General

13.1 **Entire agreement.** This Agreement, together with the Order and any documents referenced in them, is the entire agreement between the parties regarding the Commercial Edition and supersedes prior discussions. It does not supersede or limit the MIT License for the Core.

13.2 **Amendment and waiver.** Amendments must be in writing signed by both parties. A waiver is effective only in writing and only for the specific instance.

13.3 **Assignment.** Neither party may assign this Agreement without the other's prior written consent, except to an affiliate or in connection with a merger, acquisition or sale of substantially all assets, provided the assignee assumes the obligations. `[CONFIRM]`

13.4 **Severability; no third-party beneficiaries.** If a provision is unenforceable, the remainder stays in effect. There are no third-party beneficiaries, except as expressly stated.

13.5 **Notices.** Notices must be in writing to the addresses in the Order or to `[NOTICE EMAIL]` / `[LICENSOR ADDRESS]` and `[LICENSEE NOTICE ADDRESS]`.

13.6 **Force majeure.** `[OPTIONAL]`

## 14. Contact

- Licensor contact for licensing and notices: `[CONTACT NAME]`, `[CONTACT EMAIL]`, `[POSTAL ADDRESS]`.
- Licensee contact: `[LICENSEE CONTACT NAME]`, `[LICENSEE EMAIL]`, `[LICENSEE ADDRESS]`.
- Before signing, also see the repository's [GitHub Discussions](https://github.com/taodbhip/taodb/discussions) / [Issues](https://github.com/taodbhip/taodb/issues). No email address or phone number is published yet; the placeholders above must be completed in the signed agreement.

## Schedule A — Order Form Fields

| Field | Value |
|---|---|
| Licensee legal name | `[ ]` |
| Plan | `[team / enterprise]` |
| Seats | `[ ]` (default 25 for team; unlimited or custom for enterprise) |
| Teams | `[ ]` (default 10 for team; unlimited or custom for enterprise) |
| Workspaces / data roots | `[ ]` |
| Term | `[start date]` – `[end date]` |
| Fees and currency | `[ ]` |
| Payment terms | `[ ]` |
| Renewal terms | `[ ]` |
| Support / deployment assistance | `[ ]` (none by default) |
| SLA | `[none by default]` |
| Governing law / venue | `[ ]` |
| Special terms | `[ ]` |

Signed by: `[NAME, TITLE, DATE]` (Licensor) · `[NAME, TITLE, DATE]` (Licensee)

---

**See also:** [COMMERCIAL.md](COMMERCIAL.md) · [Pricing (English)](docs/en/pricing.md) · [定价（中文）](docs/zh/pricing.md) · [PRIVACY.md](PRIVACY.md) · [LICENSE](LICENSE) · [Documentation](docs/en/index.md)
