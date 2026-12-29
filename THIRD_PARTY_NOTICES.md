# Third-Party Notices

This project ships with or builds upon third-party open-source packages across `backend/`, `frontend/`, `contracts/`, and `core-engine/`.

- **Core Engine (`core-engine/`):** Zero external runtime dependencies (`fairpay-core` is licensed under MIT).
- **Backend (`backend/`) & Frontend (`frontend/`):** Direct dependencies use permissive licenses (MIT, Apache-2.0, ISC, BSD-2-Clause, BSD-3-Clause, 0BSD).
- **Transitive / Optional Notices:**
  - `rpc-websockets@9.3.6` (`LGPL-3.0-only`) — transitive dependency of WalletConnect/Reown Solana adapter in `frontend/`.
  - `web3-utils@1.10.4` (`LGPL-3.0`) — dev-only transitive dependency of `solidity-coverage` in `contracts/` (not shipped in production).

Full license texts for installed npm packages are located in each package's `node_modules/<package>/LICENSE` file.
