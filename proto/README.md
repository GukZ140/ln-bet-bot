# Archivos Proto de LND

Descarga los proto oficiales de LND desde:
https://github.com/lightningnetwork/lnd/tree/master/lnrpc

Archivos necesarios:
- lightning.proto  → RPC principal (GetInfo, LookupInvoice)
- invoices.proto   → Hold Invoices (AddHoldInvoice, SettleInvoice, CancelInvoice, SubscribeSingleInvoice)
- router.proto     → Pagos salientes (SendPaymentV2 para keysend)

Comando rápido:
  curl -O https://raw.githubusercontent.com/lightningnetwork/lnd/master/lnrpc/lightning.proto
  curl -O https://raw.githubusercontent.com/lightningnetwork/lnd/master/lnrpc/invoicesrpc/invoices.proto
  curl -O https://raw.githubusercontent.com/lightningnetwork/lnd/master/lnrpc/routerrpc/router.proto
