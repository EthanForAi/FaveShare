package com.localpocket.android.platform

import android.app.Activity
import android.content.Context
import com.android.billingclient.api.*
import com.localpocket.shared.state.SubscriptionState
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.asSharedFlow

/**
 * Google Play Billing on the device (design D12): no server, the library's purchase state is
 * trusted, as the Apple apps trust StoreKit 2. Product [SubscriptionState.MONTHLY_ID]
 * (first month free, then $0.99/month — set up in Play Console).
 */
class PlayBilling(context: Context) : SubscriptionState.Billing {
    private val changes = MutableSharedFlow<Unit>(extraBufferCapacity = 4)
    private val client = BillingClient.newBuilder(context.applicationContext)
        .setListener { r, purchases -> if (r.responseCode == BillingClient.BillingResponseCode.OK) acknowledge(purchases.orEmpty()); changes.tryEmit(Unit) }
        .enablePendingPurchases(PendingPurchasesParams.newBuilder().enableOneTimeProducts().build())
        .enableAutoServiceReconnection()
        .build()

    /** The offer's price text ("$0.99"), after [product]. */
    var priceText: String? = null; private set
    private var details: ProductDetails? = null

    private suspend fun connected(): Boolean {
        if (client.isReady) return true
        val d = CompletableDeferred<Boolean>()
        client.startConnection(object : BillingClientStateListener {
            override fun onBillingSetupFinished(r: BillingResult) { d.complete(r.responseCode == BillingClient.BillingResponseCode.OK) }
            override fun onBillingServiceDisconnected() { if (!d.isCompleted) d.complete(false) }
        })
        return d.await()
    }

    override suspend fun entitlement(): SubscriptionState.State {
        if (!connected()) return SubscriptionState.State.Inactive
        val r = client.queryPurchasesAsync(QueryPurchasesParams.newBuilder().setProductType(BillingClient.ProductType.SUBS).build())
        val p = r.purchasesList.firstOrNull { SubscriptionState.MONTHLY_ID in it.products && it.purchaseState == Purchase.PurchaseState.PURCHASED }
            ?: return SubscriptionState.State.Inactive
        acknowledge(listOf(p))
        return SubscriptionState.State.Active(null, false)
    }

    override fun updates(): Flow<Unit> = changes.asSharedFlow()

    override suspend fun restore() { changes.tryEmit(Unit) }

    suspend fun product(): ProductDetails? {
        if (!connected()) return null
        details?.let { return it }
        val q = QueryProductDetailsParams.newBuilder().setProductList(listOf(
            QueryProductDetailsParams.Product.newBuilder().setProductId(SubscriptionState.MONTHLY_ID).setProductType(BillingClient.ProductType.SUBS).build(),
        )).build()
        val d = client.queryProductDetails(q).productDetailsList?.firstOrNull() ?: return null
        details = d
        priceText = d.subscriptionOfferDetails?.lastOrNull()?.pricingPhases?.pricingPhaseList?.lastOrNull()?.formattedPrice
        return d
    }

    /** Opens Play's purchase sheet. False when Play is not available. */
    suspend fun buy(activity: Activity): Boolean {
        val d = product() ?: return false
        val offer = d.subscriptionOfferDetails?.firstOrNull()?.offerToken ?: return false
        val params = BillingFlowParams.newBuilder().setProductDetailsParamsList(listOf(
            BillingFlowParams.ProductDetailsParams.newBuilder().setProductDetails(d).setOfferToken(offer).build(),
        )).build()
        return client.launchBillingFlow(activity, params).responseCode == BillingClient.BillingResponseCode.OK
    }

    private fun acknowledge(ps: List<Purchase>) {
        for (p in ps) if (p.purchaseState == Purchase.PurchaseState.PURCHASED && !p.isAcknowledged) {
            client.acknowledgePurchase(AcknowledgePurchaseParams.newBuilder().setPurchaseToken(p.purchaseToken).build()) { changes.tryEmit(Unit) }
        }
    }
}
